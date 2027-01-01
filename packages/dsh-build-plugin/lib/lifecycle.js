import { installTurnChanges } from './runtime/turn-changes.js';
import { openWorkspace, releaseWorkspace } from './runtime/workspace-panel.js';
import { explicitResume, verifyExplicitResume } from './runtime/team-session.js';
import { buildDisplayPickerControlEvent, buildJumpPickerControlEvent, buildRewindPickerControlEvent, buildStatusPickerControlEvent, buildUsageControlEvent } from './pickers.js';
import { refreshModelPanel, watchModelCatalog } from './runtime/model-panel.js';
import { openAuxiliaryPanel, refreshAuxiliaryPanel } from './runtime/auxiliary-panel.js';
import { buildModelPickerFlatEvent, buildPermissionPickerEvent, buildPermissionPresetsEvent, buildResyncEvent, buildSettingsPickerControlEvent, computeCurrentPermission, pushModelDetail, projectSettingsPicker, refreshPermissionCatalogSurfaces, requestQuit } from './pickers.js';
import { directWorkspace } from './runtime/workspace.js';
import { canFork } from './runtime/session-fork.js';
import { admitForkBoundary, transitionToFork } from './runtime/session-transition.js';
import { SNAPSHOT_PUSH_INTERVAL_MS, pushQueueSnapshot, queuePayload, startWorkSurfaces } from './runtime/queue-actions.js';
//! Moved out of `index.ts` (lifecycle.ts).
import { buildResumePickerControlEvent, chatStartEvent, claimOrCreateAgent, createOrResumeAgent, gitInfoCache, liveSessionsStatusOf, newSessionFromCommand, noteResumePickerActivity, planStartupSession, pushControlNew, recordSessionSeen, releaseResumeSnapshot, resolveSessionLineage, resolveStartupScreenModePayload, resolveStartupSessionAtBoot, resumeGuardHint, sessionResetEvent } from './runtime/session-startup.js';
import { recordSessionOpened } from './runtime/session-startup.js';
import { observeViewportIdentity, refreshViewportCheckpoint } from './runtime/resume-viewport-runtime.js';
import { diagnosticText } from './runtime/model-diagnostics.js';
import { McpDiagnostics } from './runtime/mcp-diagnostics.js';
import { readOrcaHooks } from './runtime/orca-hooks.js';
import { readDoctorReport } from './runtime/doctor.js';
import { AccountBalance } from './runtime/account-balance.js';
import { SessionId } from '@deepseek-ai/dsh-session';
import { UserSettingsLayer, watchUserSettings } from './config/user-settings.js';
import { EventBatcher } from './batcher.js';
import { shellDeliveries } from './runtime/shell-exit.js';
import { repushInlineShells } from './runtime/inline-shell.js';
import { foldTurnCopyText, PresentationProjector } from './projection.js';
import { attachmentImageLimits } from './attachments.js';
import { messageId } from './runtime/submission-queue.js';
import { loadNativeBinding } from './native.js';
import { RESYNC_CONTROL_SEQ, isEligibleActivityEvent, maxActivitySeqOf, withSessionAddress, historyBatchTransport } from './types.js';
import { clipboard } from './runtime/clipboard.js';
import { HISTORY_PROJECTION_VERSION, prefixAffectedBySuffix, prefixDigest } from './history-prefix.js';
import { buildDisplayConfigPayload, buildStatusConfigPayload } from './config/schema.js';
import { settingsWritePending } from './config/settings-commit.js';
import { localeForSetting } from './config/language.js';
import { inWindowLocale, setUiLocale, uiLocale, t } from './i18n.js';
import { ConfigStore } from './config/scopes.js';
import { latestSessionTitle } from './session-picker.js';
import { ToolPresenter } from './tools.js';
import { ApprovalAnswerer } from './approval.js';
import { QuestionBridge } from './questions.js';
import { CommandBridge } from './commands.js';
import { buildLoginListingEvent, buildLoginRows, buildLoginUnavailableEvent, loginRowFlowKey, loginRowFromRowId } from './login.js';
import { LoginBridge } from './login-bridge.js';
import { AccountLoginBridge } from './login-account.js';
import { buildNativeLoginRows, dropNativeDisabledRows, nativeDisabledNotices } from './login-native.js';
import { LoginProfileEnabler } from './login-profile.js';
import { buildLogoutListingEvent, buildLogoutTargets, buildLogoutUnreadableEvent, LogoutTargetsUnreadableError, runLogout, } from './login-logout.js';
import { RuntimeSnapshotBuilder } from './runtime/snapshot.js';
import { readPlanGoal } from './runtime/plan-goal.js';
import { installConsoleCapture, releaseConsoleCapture } from './runtime/diagnostics.js';
import { pushAgentPreset } from './runtime/agent-preset.js';
import { disposeLiveEntry, ensureLiveEntry, isWindowEntry } from './runtime/live-entry.js';
import { reconcileDispatches, reconcileSubmissions } from './runtime/submission-receipt.js';
import { advanceSessionWatermark, currentLiveEntryOf, currentSessionIdOf, liveTableOf, sessionWatermark } from './runtime/state.js';
export function captureChatSurfaceOwnership(state) {
    const entry = currentLiveEntryOf(state);
    return { entry, store: entry?.configStore ?? null };
}
export function chatSurfaceOwnershipHeld(state, owned) {
    return (!state.disposed &&
        currentLiveEntryOf(state) === owned.entry &&
        (owned.entry === null ? owned.store === null : owned.entry.configStore === owned.store));
}
/**
 * The one resolved display/status control batch. `pushConfigs` addresses it to
 * the current window; `prependInitialConfig` addresses it to the explicit bind
 * session. Empty while either effective value is still unresolved.
 */
function configControlEvents(state, sessionId) {
    if (state.displayEffective === null || state.statusEffective === null)
        return [];
    const display = buildDisplayConfigPayload(state.displayEffective, state.thinkingDefault, state.showTimelineEffective ?? false, state.thinkingRevision);
    return [
        withSessionAddress({
            seq: RESYNC_CONTROL_SEQ,
            kind: 'display_config',
            payload: {
                ...display,
                ...(state.themeEffective !== undefined && { theme: state.themeEffective }),
                items: { ...display.items, deliverables: state.presentEnabled ?? true },
            },
            control: true,
        }, sessionId),
        withSessionAddress({
            seq: RESYNC_CONTROL_SEQ,
            kind: 'status_config',
            payload: buildStatusConfigPayload(state.statusEffective),
            control: true,
        }, sessionId),
    ];
}
/**
 * Push the resolved Phase 2 configs to the Rust TUI as control events
 * (`display_config` + `status_config`, version 2 — never durable log entries;
 * `RESYNC_CONTROL_SEQ` + `control: true`). No-op until the TUI has started.
 * The Phase 1 `config` kind is no longer pushed (Rust 保留接收端兼容；
 * 升级只推新 kind)。
 */
function pushConfigs(state) {
    if (state.native === null || !state.tuiReady || !state.deliveredWindow || state.deliveredWindow.instance !== currentLiveEntryOf(state)?.instance)
        return;
    const events = configControlEvents(state, currentSessionIdOf(state));
    if (events.length === 0)
        return;
    state.native.pushEvents(events);
}
/**
 * the same resolved config snapshot, built BEFORE `tuiReady` so both bind
 * paths can put it in front of the durable replay. This is not a second config
 * source: it reads the values `recomputeSettings()` already resolved, and the
 * later `pushConfigs()` push stays the idempotent refresh.
 */
export function prependInitialConfig(state, initialEvents, sessionId) {
    return [...configControlEvents(state, sessionId), ...initialEvents];
}
/**
 * Push a Chinese `command_result` feedback line (control tier).
 * `outcome` is an OPTIONAL payload field
 * ('success' | 'error' | 'warning') consumed by the Rust ✓/⚠/✗ hint split;
 * absent = neutral (no prefix, gray). Backward compatible both ways.
 */
export function pushCommandResult(state, text, outcome, toast = false) {
    if (state.deliveredWindow && !state.releasedWindow && currentLiveEntryOf(state)?.sessionId !== state.deliveredWindow.sessionId)
        return;
    pushControlNew(state, {
        seq: RESYNC_CONTROL_SEQ,
        kind: 'command_result',
        payload: { text, ...(outcome === undefined ? {} : { outcome }), ...(toast && { toast }) },
        control: true,
    });
}
export function copyTextAndReport(state, action) {
    const root = state.sideParent ?? state;
    const native = root.native;
    if (!native)
        return;
    const target = { native, connected: () => root.native === native && root.tuiReady && !root.disposed };
    const sessionId = currentSessionIdOf(state);
    const selection = action.type === 'selection-copy';
    const identity = selection ? { requestId: action.requestId, view: action.view }
        : { ...(action.requestId && { requestId: action.requestId }), ...(action.scope && { scope: action.scope }) };
    void clipboard.enqueue({ kind: selection ? 'selection' : 'manual', target, text: action.text }).then(result => {
        if (!target.connected() || state.disposed)
            return;
        const payload = result.kind === 'failed'
            ? { ...identity, ok: false, status: 'failed', reason: result.reason }
            : { ...identity, ok: true, status: result.kind, destination: result.kind,
                ...(result.kind === 'file' && { path: result.path }) };
        pushControlNew(state, { seq: RESYNC_CONTROL_SEQ, kind: 'copy_result', control: true, sessionId, payload });
    }).catch(() => undefined);
}
/** Restore the host's current facts after either replay path. No pending
 * callbacks, queue rows or writing actions are reconstructed from history. */
export function reconcileWindow(state, entry, log) {
    if (state.disposed || entry.rebindActive || currentLiveEntryOf(state) !== entry
        || state.deliveredWindow?.instance !== entry.instance)
        return;
    entry.approvalAnswerer?.repushPending();
    entry.questionBridge?.repushPending();
    repushInlineShells(state, entry.sessionId);
    entry.queueProjection.reconcile(entry.handle.agent, entry.submitLane);
    reconcileDispatches(state, entry.handle.agent, log);
    pushQueueSnapshot(state);
    entry.snapshotBuilder?.resetForBind(log, entry.durableTurnLoadWatermark);
    void entry.snapshotBuilder?.refresh();
    reconcileSubmissions(state, entry, log);
}
export async function enterChat(ctx, config, state, logger, handle, tuiAlreadyStarted, opts) {
    const callbacks = state.callbacks;
    if (callbacks === undefined)
        throw new Error('Runtime callbacks must be composed before chat entry');
    const agent = handle.agent;
    // 活会话表条目是 unique owner：get-or-create。存活面只装一次（切走后
    // 重用），观察面每次 bind 重装，重放面每次执行（整卷新折）。A direct
    // start that is refused or fails must unwind a freshly created entry — its
    // listeners, timers and streams would otherwise linger until plugin dispose.
    // A pre-existing entry (rebind) is left alone.
    const entryBefore = liveTableOf(state).get(String(agent.session.id));
    const entry = ensureLiveEntry(state, handle);
    const entryCreated = entryBefore !== entry;
    // A refused or failed direct start must not leave the just-created entry
    // (its listeners, timers and streams) behind until plugin dispose. A
    // pre-existing entry (rebind) is never touched here.
    const unwindCreatedEntry = () => {
        if (!entryCreated)
            return;
        const failures = disposeLiveEntry(state, entry, { clear: true });
        if (failures.length > 0) {
            logger.warn(`[dsh-build-tui] failed-entry cleanup: ${failures.join('; ')}`);
        }
    };
    const firstBind = entry.projector === null;
    const chatSessionId = entry.sessionId;
    const candidate = { sessionId: chatSessionId, instance: entry.instance, generation: state.transitionCoordinator.generation };
    // Retire the old observation before the replay awaits, even on a direct
    // rebind of the same handle. A normal switch already did this at unbind.
    const previous = currentLiveEntryOf(state);
    if (previous?.disposeQueueWatch) {
        const stop = previous.disposeQueueWatch;
        previous.disposeQueueWatch = null;
        stop();
    }
    state.activeSessionId = chatSessionId;
    // 冷恢复水位在条目的首次 bind 上折算；重绑（切回）不重置 —— 保活
    // 期间没有冷加载，任何开放 tail 都按本进程 live 算。
    // Cancel a status refresh that began while this session was in the background:
    // its half-built frame belongs to the previous observation window and must not
    // land after the new session_reset.
    entry.snapshotBuilder?.invalidatePending();
    const selection = agent.model.current();
    logger.info(`[dsh-build-tui] agent ready session=${agent.id} provider=${selection?.provider ?? '?'} model=${selection?.model ?? '?'} seq=${agent.session.seq}`);
    const commandsRegistry = (agent.ctx?.get('commands') ?? (state.sideParent ? undefined : ctx.get('commands')));
    const store = entry.configStore ??= opts?.restoreSettings ?? new ConfigStore(new UserSettingsLayer(ctx, config, logger), () => agent.session.header.cwd);
    if (opts?.restoreSettings === undefined || store.current === null) {
        try {
            store.adoptLatest({ allowBootFallback: true });
        }
        catch (error) {
            logger.warn(`[dsh-build-tui] settings kept during session entry: ${String(error)}`);
        }
    }
    if (state.startupModeEffective === null) {
        state.startupModeEffective = store.startupModeProject()?.startupMode
            ?? store.startupModeUser().startupMode ?? 'fullscreen';
    }
    const recomputeSettings = () => inWindowLocale(state, () => {
        const applied = store.current;
        if (!applied)
            return;
        const previousJobOutputThrottle = state.jobOutputThrottleEffective;
        const prevLocale = uiLocale();
        state.displayEffective = applied.display;
        state.statusEffective = applied.status;
        state.showTimelineEffective = applied.showTimeline;
        state.languageEffective = applied.language;
        state.themeEffective = applied.theme;
        state.jobOutputThrottleEffective = applied.jobOutputThrottle;
        if (state.presentEnabled !== undefined) {
            state.presentEnabled = applied.presentEnabled;
        }
        state.thinkingDefault = state.thinkingSetting?.project() ?? state.thinkingDefault;
        state.thinkingRevision = state.thinkingSetting?.currentRevision ?? state.thinkingRevision;
        if (!state.sideParent)
            setUiLocale(localeForSetting(applied.language));
        if (previousJobOutputThrottle !== applied.jobOutputThrottle)
            void entry.workSurfaces?.refresh(false);
        if (uiLocale() !== prevLocale) {
            void pushAgentPreset(ctx, state, agent);
            logger.info(`[dsh-build-tui] locale switched: ${uiLocale()}`);
            if (entry.commandBridge !== null && commandsRegistry !== undefined) {
                entry.disposeCommands?.();
                entry.disposeCommands = entry.commandBridge.install({
                    commands: commandsRegistry,
                    skills: ctx.get('skills'),
                    agentPresets: ctx.get('agentPresets'),
                    workingDirectory: ctx.get('workingDirectory'),
                    on: (name, listener) => ctx.on(name, () => inWindowLocale(state, listener)),
                }, agent);
            }
            void entry.snapshotBuilder?.refresh();
        }
        if (state.statusEffective.deepseekBalance)
            state.accountBalance?.refresh();
        pushConfigs(state);
    });
    entry.recomputeConfigs = recomputeSettings;
    entry.disposeVisibilityWatch?.();
    const settingsWatchOwnership = captureChatSurfaceOwnership(state);
    entry.disposeVisibilityWatch = watchUserSettings(ctx, () => {
        if (!chatSurfaceOwnershipHeld(state, settingsWatchOwnership))
            return;
        try {
            const previousThinkingRevision = state.thinkingRevision;
            state.thinkingSetting?.reconcile();
            if (store.observeNoiseReduction()) {
                state.jobOutputThrottleEffective = store.current?.jobOutputThrottle ?? null;
                void entry.workSurfaces?.refresh(false);
            }
            const nextThinking = state.thinkingSetting?.project();
            if (nextThinking !== undefined && (nextThinking !== state.thinkingDefault
                || state.thinkingSetting?.currentRevision !== previousThinkingRevision)) {
                recomputeSettings();
            }
            projectSettingsPicker(state);
        }
        catch (error) {
            logger.warn(`[dsh-build-tui] settings projection failed after document-updated: ${String(error)}`);
        }
    });
    recomputeSettings();
    // 全部随条目存活面只装一次（切走不拆、切回重用——切回时
    // `entry.X` 已非 null 直接跳过）；平面镜像锁步。
    const toolsRegistry = ctx.get('tools');
    if (entry.toolPresenter === null)
        entry.toolPresenter = new ToolPresenter(toolsRegistry, agent);
    const pushInteraction = (event) => {
        const window = state.deliveredWindow;
        if (state.native && state.tuiReady && !state.disposed && isWindowEntry(state, entry)
            && window?.instance === entry.instance && window.sessionId === entry.sessionId) {
            try {
                state.native.pushEvents([event]);
            }
            catch (error) {
                // Fail a new foreground request if it cannot be shown. A later
                // receipt cannot undo a host decision or throw from an abort listener.
                const phase = event.payload.phase;
                if (event.kind === 'approval_request' || phase === 'blocking' || phase === 'timed')
                    throw error;
                logger.warn(`[dsh-build-tui] could not display interaction update: ${event.kind}`);
            }
        }
    };
    if (entry.approvalAnswerer === null) {
        entry.approvalAnswerer = new ApprovalAnswerer(entry, pushInteraction);
        entry.disposeApproval = entry.approvalAnswerer.install(agent);
    }
    if (entry.questionBridge === null) {
        entry.questionBridge = new QuestionBridge(entry, agent, pushInteraction);
        entry.disposeQuestions = entry.questionBridge.install();
    }
    state.presetAvailable = ctx.get('agentPresets') !== undefined;
    if (entry.commandBridge === null) {
        state.mcpDiagnostics ??= new McpDiagnostics(ctx, state);
        const userTerminal = state.userTerminal;
        entry.commandBridge = new CommandBridge((event) => {
            // interaction 桥 sink 盖本绑定会话址。
            // sink 加窗口门（同上）。
            if (state.native !== null && state.tuiReady && isWindowEntry(state, entry) && state.deliveredWindow?.instance === entry.instance) {
                state.native.pushEvents([withSessionAddress(event, chatSessionId)]);
            }
        }, () => requestQuit(ctx, state, logger), {
            sidePane: state.sideParent !== undefined,
            displayPickerEvent: () => buildDisplayPickerControlEvent(state),
            statusPickerEvent: () => buildStatusPickerControlEvent(state),
            reloadSettings: () => {
                if (settingsWritePending(store)) {
                    return { outcome: 'warning', text: t('cmd.reload.pending') };
                }
                let changed;
                try {
                    changed = store.adoptLatest();
                }
                catch (error) {
                    return { outcome: 'error', text: t('cmd.reload.failed', { reason: diagnosticText(error instanceof Error ? error.message : String(error)) }) };
                }
                if (changed) {
                    recomputeSettings();
                    projectSettingsPicker(state);
                }
                return { outcome: 'success', text: t(changed ? 'cmd.reload.updated' : 'cmd.reload.current') };
            },
            usageEvent: () => {
                state.accountBalance?.refresh();
                return buildUsageControlEvent(state);
            },
            screenModeEvent: (mode) => {
                // 显式模式切换即 `remember` 的进程内记忆
                // （模式本体仍由 Rust 权威，这里只记账）。
                state.lastScreenMode = mode;
                if (state.sideParent)
                    state.sideParent.lastScreenMode = mode;
                return {
                    seq: RESYNC_CONTROL_SEQ,
                    kind: 'screen_mode',
                    payload: { mode },
                    control: true,
                };
            },
            // `/transcript` 全量转写逃逸面（Minimal 下 Rust
            // print-once 输出；Fullscreen 由 Rust 给中性指引）。
            transcriptEvent: () => ({
                seq: RESYNC_CONTROL_SEQ,
                kind: 'transcript_request',
                payload: {},
                control: true,
            }),
            openMcp: () => { if (isWindowEntry(state, entry))
                state.mcpDiagnostics?.open(); },
            doctorEvent: async () => {
                const ownership = captureChatSurfaceOwnership(state);
                const selection = agent.model.current();
                const report = await readDoctorReport({
                    ctx,
                    agent,
                    ...(selection === null || selection === undefined
                        ? {}
                        : { provider: String(selection.provider), model: String(selection.model) }),
                    locale: uiLocale(),
                });
                if (!chatSurfaceOwnershipHeld(state, ownership))
                    return undefined;
                return {
                    seq: RESYNC_CONTROL_SEQ,
                    kind: 'doctor',
                    payload: {
                        items: report.items.map(item => ({ ...item })),
                        attention: report.attention.map(({ label, value }) => ({ label, value })),
                        host: report.host.map(({ label, value }) => ({ label, value })),
                    },
                    control: true,
                };
            },
            expandEvent: () => ({
                seq: RESYNC_CONTROL_SEQ,
                kind: 'expand',
                payload: {},
                control: true,
            }),
            // rewind /undo 的 rewind picker 控制事件（payload 与原 fork_picker
            // 同形；fork picker 死路径已删）。
            rewindPickerEvent: () => buildRewindPickerControlEvent(state),
            // bare `/jump` picker control event (no target/pre-fill).
            jumpPickerEvent: () => buildJumpPickerControlEvent(state),
            // rework: `/timeline` is a mode-guarded control request. Rust reads
            // its ACTUAL current screen mode at apply time; only Fullscreen flips
            // and emits `timeline-toggle`, which the action handler persists through
            // the existing `showTimeline` settings chain. No TS mode mirror.
            timelineToggleEvent: () => ({
                seq: RESYNC_CONTROL_SEQ,
                kind: 'timeline_toggle',
                payload: {},
                control: true,
            }),
            // `/fork` 只折取一次日志。先同步核对最后一个 turn/end，
            // 避免成功提示覆盖拒绝原因。显式指令只预填到子会话草稿。
            forkNow: (directive) => {
                if (state.disposed || state.inputStopped || state.restartBusy) {
                    pushCommandResult(state, t('fork.switch_in_progress'), 'error');
                    return 'rejected';
                }
                const admission = admitForkBoundary(state, undefined);
                if (admission === null)
                    return 'rejected';
                void transitionToFork(ctx, config, state, logger, undefined, { directive, admission }).catch((error) => {
                    logger.error(`[dsh-build-tui] branch transition crashed: ${error instanceof Error ? error.stack ?? error.message : String(error)}`);
                });
                return 'started';
            },
            // `/model` 无参推扁平列表（取代 providers
            // 阶段）；带参直切与 `/effort` 经 actions 的 TS 侧实现（effort
            // 枚举校验在动作侧，Rust 不持策略）。
            modelPickerEvent: () => buildModelPickerFlatEvent(ctx, state),
            openAuxiliary: () => openAuxiliaryPanel(ctx, state),
            modelDirectSwitch: (name, effort) => callbacks.modelDirectSwitch(name, effort),
            effortCommand: (arg) => callbacks.effortCommand(arg),
            // 用户级 `/thinking on|off`。TS 动作侧只写
            // user 层并重算 effective；Rust 经 display_config 的 thinking 默认态
            // 即时更新当前节点/流式与后续内容。
            thinkingCommand: (mode) => callbacks.thinkingCommand(mode),
            permissionPickerEvent: () => buildPermissionPickerEvent(ctx, state),
            openSide: (input, line) => {
                const root = state.sideParent ?? state;
                const parent = state.sideParent ? currentLiveEntryOf(root)?.handle.agent : agent;
                if (parent && (!state.sideParent || agent.session.header.parentSession === parent.id)) {
                    root.sideChats?.command(parent, input ?? '', !!state.sideParent, line);
                }
            },
            sideQueueAvailable: () => entry.queueProjection.snapshot(agent, entry.submitLane).length > 0,
            closeShell: () => userTerminal?.close(agent) ?? Promise.resolve(false),
            todoEvent: () => ({
                seq: RESYNC_CONTROL_SEQ,
                kind: 'todo_open',
                payload: {},
                control: true,
            }),
            queueEvent: () => {
                // no empty panel. The projection (staged lane + host Inbox) is
                // the one emptiness authority; `/queue` reports inline instead.
                const items = entry.queueProjection.snapshot(entry.handle.agent, entry.submitLane);
                if (items.length === 0)
                    return undefined;
                return {
                    seq: RESYNC_CONTROL_SEQ,
                    kind: 'submission_queue_open',
                    payload: queuePayload(entry, items),
                    control: true,
                };
            },
            tasksEvent: () => ({
                seq: RESYNC_CONTROL_SEQ,
                kind: 'tasks_pane_open',
                payload: {},
                control: true,
            }),
            // `/copy` 复制最近 Assistant：带 N 时复制
            // 第 N 回合全文（scope/turn 经 copy_request 载荷交 Rust 投影折取）。
            copyEvent: (turn) => ({
                seq: RESYNC_CONTROL_SEQ,
                kind: 'copy_request',
                payload: (turn === undefined
                    ? { scope: 'latest-assistant' }
                    : { scope: 'turn', turn }),
                control: true,
            }),
            // `/copy <N>` 回合折取改走 TS 投影 —— Rust
            // turn 折取按「组头间全部非空 body」收取，fold-only 技术节点（请求
            // 组装、queue splice、title-llm）的原始 JSON body 一并泄漏进剪贴板。
            // 这里只读 Session Log（foldTurnCopyText：user+assistant 正文、回合
            // 边界与 Rust 锚表同源），不建第二份消息状态；缺回合给中性提示（
            // 与 Rust COPY_NO_TURN 同文案）。scope 预折好，Rust 原样回显
            // 「已复制 · 回合 N 全文」—— toast 与合同文案一致。
            copyTurn: (turn) => {
                const session = entry.session;
                const text = foldTurnCopyText(session.snapshotEvents(), turn);
                if (text === null) {
                    pushCommandResult(state, t('copy.no_turn', { n: turn }));
                    return;
                }
                copyTextAndReport(state, { type: 'copy', text, scope: t('copy.scope.turn', { n: turn }) });
            },
            canSteer: true,
            // resume 守卫（live 折算）+ 会话选择器数据面。
            resumeGuardHint: () => resumeGuardHint(ctx, state),
            resumePickerEvent: () => buildResumePickerControlEvent(ctx, state, undefined, logger),
            openWorkspace: () => openWorkspace(ctx, state),
            newSession: () => newSessionFromCommand(ctx, config, state, logger),
            // （七）：`/settings` 浮层数据面（字段表 + scope +
            // revision）；保存经 `config-save` 返回分字段结算结果。
            settingsPickerEvent: () => {
                void pushAgentPreset(ctx, state, agent);
                return buildSettingsPickerControlEvent(state);
            },
            openAgentPreset: ctx.get('agentPresets') === undefined ? undefined : () => pushAgentPreset(ctx, state, agent, 'picker'),
            // `/login` `/logout` 的登录列表数据面（统一行身份模型
            // src/login.ts，只读宿主活面，零写入）。`ctx.authorization` 缺失 →
            // 一行中性 command_result 降级（不崩）。revision 只在真正推送时由
            // CommandBridge.pushLoginListing 推进 —— `/login <provider>` 的解析
            // 构建不推不占号，已打开的面板不受干扰。
            // 原生映射行（DeepSeek key 通道）并入列表——每行三项启动
            // 核对，任一对不上该行停用并经 logger.error 响亮失败（点名行/字段，
            // src/login-native.ts）；账号通道只核对登记。
            // 停用的账号行由 dropNativeDisabledRows
            // 从列表摘除，停用本身经 nativeDisabledNotices 给用户可见的 warning
            // command_result——不再只进 logger。
            loginListingEvent: async () => {
                const loginSurface = {
                    authorization: ctx.get('authorization'),
                    credentials: ctx.get('credentials'),
                    settings: ctx.get('settings'),
                    // 的状态语义：账号行只据公开账号视图（getState）标
                    // 已登录/未登录；读失败或服务缺席折成「状态未知」，不读
                    // controller 内部、不建第二真相。
                    account: ctx.get('deepseekAccount'),
                };
                const rows = await buildLoginRows(loginSurface, state);
                if (rows === null)
                    return buildLoginUnavailableEvent();
                const native = await buildNativeLoginRows({
                    llm: ctx.get('llm'),
                    authorization: loginSurface.authorization,
                    settings: loginSurface.settings,
                    credentials: loginSurface.credentials,
                    deepseekAccount: ctx.get('deepseekAccount'),
                    logger,
                });
                // 核对不过的行必须真的从列表消失——账号行由
                // seam flow 产出，在这里按 disabled 摘除；且停用要有用户可见呈现
                // （每条一行 warning command_result，点名行与原因），不得只进
                // logger、更不得把 disabled 丢弃。
                const merged = dropNativeDisabledRows([...rows, ...native.rows], native.disabled);
                for (const notice of nativeDisabledNotices(native.disabled)) {
                    pushCommandResult(state, notice.text, notice.outcome);
                }
                const revision = (entry.commandBridge?.loginRevision ?? 0) + 1;
                return buildLoginListingEvent(merged, revision, '');
            },
            // `/login <provider>` 直达与 listing 的 login-select →
            // LoginBridge.begin。每次 begin 现场构造本次尝试的桥（spec：依赖
            // 注入 pushControl/pushResult/resolveRow/authorization/credentials/
            // logger）；revision 从会话指针续起，推送经 advanceLoginRevision 写
            // 回 —— 判据只认推送过的帧。交接：同 key 旧桥整体移交（呈现权 +
            // record-updated 订阅 —— 旧「本次尝试」参照已过期）；异 key 未结算
            // 旧桥静音（帧面无 key 维度，跨尝试交错会误导；同一 key 不出现两次
            // 结算）。settled/record-updated 两个宿主事件只带 key 无尝试身份，
            // 订阅面在此注入。reference 行放行进 key 臂（桥内 secret
            // prompt → 只写引用），settings 注入供写入前现读引用名。
            loginBegin: (rowId) => {
                const bridgeHost = entry.commandBridge;
                if (bridgeHost === null)
                    return 'unsupported';
                const row = loginRowFromRowId(rowId);
                if (row === null)
                    return 'unsupported';
                const key = loginRowFlowKey(row);
                const predecessor = bridgeHost.loginBridge;
                if (predecessor !== null) {
                    if (predecessor.attemptKey === key)
                        predecessor.dispose();
                    else if (!predecessor.settled)
                        predecessor.mute();
                }
                // 账号行走账号臂（startSignIn + watch 快照单源 + 宿主 join
                // 语义的在飞重入），不进 seam begin 管道（通用 flow 行规则不适用，
                // Target「DeepSeek 一等形态」）；零 TUI 写入由臂内保证。
                if (row.kind === 'account') {
                    const accountBridge = new AccountLoginBridge({
                        pushControl: (event) => {
                            bridgeHost.advanceLoginRevision(event);
                            pushControlNew(state, event);
                        },
                        pushResult: (text, outcome) => pushCommandResult(state, text, outcome, outcome === 'warning' || outcome === 'error'),
                        deepseekAccount: ctx.get('deepseekAccount'),
                        webServer: ctx.get('webServer'),
                        llm: ctx.get('llm'),
                        authorization: ctx.get('authorization'),
                        logger,
                    }, bridgeHost.loginRevision);
                    bridgeHost.loginBridge = accountBridge;
                    return accountBridge.begin(row);
                }
                // 自动启用只接 pi-ai flow 臂（模块内再按 flowKey 前缀
                // 防御一次）；账号臂零 TUI 写入，settings 缺席 → 不构造（自动启用
                // 降级为「该凭据已写入」，不崩）。
                const loginSettings = ctx.get('settings');
                const bridge = new LoginBridge({
                    pushControl: (event) => {
                        bridgeHost.advanceLoginRevision(event);
                        pushControlNew(state, event);
                    },
                    pushResult: (text, outcome) => pushCommandResult(state, text, outcome, outcome === 'warning' || outcome === 'error'),
                    resolveRow: (id) => loginRowFromRowId(id) ?? undefined,
                    authorization: ctx.get('authorization'),
                    credentials: ctx.get('credentials'),
                    settings: loginSettings,
                    ...(loginSettings === undefined
                        ? {}
                        : { autoEnable: new LoginProfileEnabler({ settings: loginSettings, logger }) }),
                    logger,
                    onSettled: (listener) => ctx.on('authorization/settled', listener),
                    onRecordUpdated: (listener) => ctx.on('credentials/record-updated', listener),
                }, bridgeHost.loginRevision);
                bridgeHost.loginBridge = bridge;
                return bridge.begin(row);
            },
            // `/logout` 的登出列表数据面（登出目标集合）与删除执行器。
            // 目标集合 = scope 为 llm-pi-ai 的 record ∪（apiKeyEnv 且引用
            // configured 的行）∪ DeepSeek 官方引用行（src/login-logout.ts，只读
            // credentials/settings 活面）；账号行在
            // `credential-stored` 时成行（登出走 signOut，第三分支）。record 臂
            // 的 profile/标记回收经 LoginProfileEnabler（归属判据与 guarded
            // unset 语义），引用臂按四行来源矩阵；反馈经 pushCommandResult 单一
            // 呈现。 （同族）：目标状态读不可确认（settings/listRecords
            // 抛错）→ 一行中性 command_result，不开空列表（静默空列表等于谎称
            // 「当前没有已登录的目标」）。
            logoutListingEvent: async () => {
                let targets;
                try {
                    targets = await buildLogoutTargets({
                        credentials: ctx.get('credentials'),
                        settings: ctx.get('settings'),
                        // 账号行（credential-stored 时成行，登出走 signOut）。
                        deepseekAccount: ctx.get('deepseekAccount'),
                        logger,
                    });
                }
                catch (error) {
                    if (error instanceof LogoutTargetsUnreadableError) {
                        logger.warn(`[dsh-build-tui] logout: target state unverifiable: ${diagnosticText(error instanceof Error ? error.message : String(error))}`);
                        return buildLogoutUnreadableEvent();
                    }
                    throw error;
                }
                const revision = (entry.commandBridge?.loginRevision ?? 0) + 1;
                return buildLogoutListingEvent(targets, revision);
            },
            logoutRun: async (rowId) => {
                const logoutSettings = ctx.get('settings');
                await runLogout({
                    credentials: ctx.get('credentials'),
                    settings: logoutSettings,
                    ...(logoutSettings === undefined
                        ? {}
                        : { enabler: new LoginProfileEnabler({ settings: logoutSettings, logger }) }),
                    // 账号行登出走 signOut（第三个分支）。
                    deepseekAccount: ctx.get('deepseekAccount'),
                    pushResult: (text, outcome) => pushCommandResult(state, text, outcome, outcome === 'warning' || outcome === 'error'),
                    logger,
                }, rowId);
            },
            // catalog failures are diagnostics only; the menu degrades
            // (last-good same identity or empty) and commands/submit stay honest.
            skillCatalogWarn: (message) => logger.warn(message),
        });
    }
    // 切换修复：注册随 bind —— 桥对象随条目只建一次，但注册在每次 bind
    // 重装（unbind 已拆；「进程级同名命令至多一份 live 注册」的不变量由此
    // 保持）。注册前防御性先拆自己（幂等），任何重绑路径都不会重复注册。
    if (commandsRegistry !== undefined) {
        entry.disposeCommands?.();
        entry.disposeCommands = entry.commandBridge.install({
            commands: commandsRegistry,
            skills: ctx.get('skills'),
            agentPresets: ctx.get('agentPresets'),
            workingDirectory: ctx.get('workingDirectory'),
            on: (name, listener) => ctx.on(name, () => inWindowLocale(state, listener)),
        }, agent);
        logger.info(`[dsh-build-tui] command registry: ${commandsRegistry.list(agent).length} command(s)`);
    }
    else {
        logger.warn('[dsh-build-tui] ctx.commands unavailable — slash commands disabled');
    }
    // 数据通道第二条 lane：durable 派生 current 值（执行合同 §2），随
    // session/event（下方 exact-agent 过滤后 onEvent）+ 1s 定时器（unref）
    // 推送；与上次 JSON 相同则跳过；canPush 门控保证 tuiReady 前不推。
    // sessionProjections / jobs 为可选服务（ctx.get），缺失时对应值全部隐藏。
    // 随条目存活面只装一次；推送出口加窗口门（后台条目的快照
    // 不投屏），1s 定时器对后台条目跳过计算（定时器本体存活）。
    if (entry.snapshotBuilder === null) {
        const sessionProjections = ctx.get('sessionProjections');
        // Count exactly the panel's owner-visible background jobs, including after a rebind.
        const jobs = agent.ctx.get('jobs')
            ? { list: () => entry.workSurfaces?.ownedJobs() ?? [] }
            : null;
        entry.snapshotBuilder = new RuntimeSnapshotBuilder({
            session: () => entry.session,
            forkAllowed: () => !state.sideParent && canFork(ctx, entry.session.id),
            // current 从持久 ref 读；permission/sessionName 为 live 派生值
            // （status_snapshot 生产者合同，runtime/snapshot.ts）。
            currentSelection: () => agent.model.current() ?? null,
            permission: () => computeCurrentPermission(ctx, state, entry.session),
            sessionName: () => {
                const st = ctx.get('sessionTitle');
                return st?.get?.(entry.session)?.title ?? null;
            },
            projections: sessionProjections ?? null,
            planGoal: () => readPlanGoal(ctx, agent),
            jobs,
            git: gitInfoCache,
            canPush: () => state.native !== null && state.tuiReady,
            locale: () => state.languageEffective ? localeForSetting(state.languageEffective) : uiLocale(),
            orcaHooksActive: async () => (await readOrcaHooks(ctx))?.orcaHooksActive,
            accountBalance: () => state.accountBalance?.display(uiLocale()),
            // （切片份额）：状态行提示段 —— 其他活会话的 running/
            // waiting。数据走唯一计算（liveSessionsStatusOf，与 resume picker
            // 载荷同源：一个计算、两个消费者，N 单一合同约束）；只列活会话表
            // 内除当前窗口外的条目。
            otherSessions: async () => {
                const currentId = state.activeSessionId;
                const ids = [...liveTableOf(state).keys()].filter((id) => id !== currentId);
                return liveSessionsStatusOf(ctx, state, ids);
            },
        }, (event) => {
            // status_snapshot lane 盖本绑定会话址（snapshot.ts
            // 的生产者不在本片白名单，出口在此盖章）。
            // 窗口门 —— 后台条目零推送。
            if (state.native !== null && state.tuiReady && isWindowEntry(state, entry) && state.deliveredWindow?.instance === entry.instance) {
                state.native.pushEvents([withSessionAddress(event, chatSessionId)]);
            }
        });
    }
    if (entry.disposeSnapshotTimer === null) {
        const timer = setInterval(() => {
            if (!isWindowEntry(state, entry))
                return; // 后台条目跳过计算，定时器存活
            entry.workSurfaces?.refreshCapacity();
            void entry.snapshotBuilder?.refresh();
        }, SNAPSHOT_PUSH_INTERVAL_MS);
        timer.unref?.();
        entry.disposeSnapshotTimer = () => clearInterval(timer);
    }
    // Replay fold: session.snapshotEvents() (immutable snapshot) → initialEvents
    // (seq-sorted, presentation-projected). The projector is shared with the
    // live firehose so per-block chunk assembly is order-correct across both.
    // Resolve any parent recorded in the Session header for display. A new
    // ordinary fork carries its one-time source separately in opts.branchSource.
    //
    // Bind ordering: the lineage read and the checkpoint identity observation
    // are the ONLY awaits between entering this function and delivering the
    // reset/replay batch. An already-installed listener must not project or
    // live-deliver during that window — every event appended there is in the
    // snapshot taken immediately afterwards, so the replay owns it exactly once.
    // `finally` clears the flag on a failed read. After the snapshot there is no
    // await, so the flag can drop before delivery.
    entry.batcher?.discardPending();
    entry.rebindActive = true;
    let lineage;
    let replaySourceEvents;
    let replayMaxSeq;
    let initialEvents;
    let replayProjector;
    // Replay completion includes durable events that produce no visible row.
    let replayThroughSeq;
    // capture the log identity the replay is read against BEFORE the fold.
    // The checkpoint writer re-observes it and refuses on a mismatch; the host's
    // flush proof is carried along, because the snapshot may hold events whose
    // background write has not landed on disk yet.
    let checkpointObservedKey;
    try {
        lineage = await resolveSessionLineage(ctx, agent.session.header.parentSession);
        checkpointObservedKey = await observeViewportIdentity(ctx, chatSessionId);
        if (state.disposed || currentLiveEntryOf(state) !== entry) {
            unwindCreatedEntry();
            return false;
        }
        // 投影出口盖本绑定会话址（projector 寿命 = 本绑定）。
        // 重放 = 整卷新折替换条目的 live 折卷状态（后台期间的旧
        // assembler 作废 —— 重放批覆盖全量，投影连续性由权威日志保证）。
        const projector = new PresentationProjector(chatSessionId, agent.session);
        // 水位链①（整卷投影）：initialEvents 的源卷 —— 两条腿（rebind 批 /
        // startTui 首屏）delivered 后按同一覆盖范围重算 maxActivitySeq。
        replaySourceEvents = agent.session.snapshotEvents();
        // 缓存 provenance 复用同一份重放数组做种子；此后只吃 live session/event，
        // 1s refresh 不再复制/扫描会话日志。
        entry.snapshotBuilder?.seedUsageCacheProvenance(agent.session, replaySourceEvents);
        replayMaxSeq = replaySourceEvents.reduce((max, event) => (typeof event.seq === 'number' ? Math.max(max, event.seq) : max), -1);
        initialEvents = projector.fold(state.sideParent ? replaySourceEvents.slice(agent.session.inheritedEventCount) : replaySourceEvents, entry.toolPresenter ?? undefined);
        replayProjector = projector;
        replayThroughSeq = replayMaxSeq >= 0 ? replayMaxSeq : undefined;
    }
    finally {
        entry.rebindActive = false;
    }
    // 按会话入账（本会话的 durable 前沿）；`lastSeq` 镜像锁步
    // 保留给不可触碰消费方（actions.ts resync 重折算、burst 探针）。水位只
    // 推进到重放卷的实际最大 seq —— `session.seq - 1` 可能已包含不在数组快照
    // 里的事件（旧实现因此可能跳过一段）。重放快照之后没有 await，事件要么
    // 已在本卷、要么在 reset 投递后由 live listener 正常处理。
    const publishWindow = () => {
        state.deliveredWindow = candidate;
        delete state.releasedWindow;
        entry.projector = replayProjector;
    };
    // 整卷投影的 delivered 回执 —— native 接受调用即成立
    // （startTui 的同源边界：接受 ≠ 用户看到，不升级）；抛错/降级路径不产生
    // 回执（水位不动）。
    const recordReplayDelivery = () => {
        const maxActivitySeq = maxActivitySeqOf(replaySourceEvents);
        recordSessionSeen(ctx, state, logger, {
            status: 'delivered',
            sessionId: String(agent.session.id),
            generation: state.transitionCoordinator.generation,
            mode: 'replay',
            ...(maxActivitySeq === undefined ? {} : { maxActivitySeq }),
        });
    };
    // Live batcher (coalesce window) → pushEvents.
    //
    // 投递回执（点名的前置问题 / 冻结形状）：sink 不再在
    // native 缺失/未 ready 时「正常返回 = 假装成功」—— 每次投递产生可判定的
    // receipt：实际调用 pushEvents 且正常返回 = delivered（maxActivitySeq =
    // 本批合格活动 seq 最大值，由 push 时的 eligibility 标签汇出）；native
    // 缺失/未 ready = skipped（未投递，水位不动）。pushEvents 抛错**原样上抛**
    //（batcher 保留该批重投），不产生回执 —— 「该投的仍要投」语义不变。
    // batcher 随条目存活面只装一次；sink 首门 = 窗口门 ——
    // 非当前窗口（后台条目）的批不投递、无回执（切片内后台流不投递，durable
    // 日志兜底；重放批在重绑时覆盖全量增量）。投递回执按投递时点的当前
    // generation 记（重用 batcher 跨 generation 诚实记账）。
    const boundSessionId = String(agent.session.id);
    if (entry.batcher === null) {
        entry.batcher = new EventBatcher((batch, activitySeqs) => {
            // `/resume` 打开期间：只记录本批的合格活动 seq（O(batch)，零磁盘）。
            // 1s 轻量刷新据此点亮未读；行序由 TS 结构合并保持，后台活动不重排。
            // 放在窗口门之前：后台会话也必须点亮它们的未读/运行徽标。
            noteResumePickerActivity(state, boundSessionId, activitySeqs);
            if (!isWindowEntry(state, entry) || state.deliveredWindow?.instance !== entry.instance)
                return;
            if (state.native === null || !state.tuiReady) {
                recordSessionSeen(ctx, state, logger, {
                    status: 'skipped',
                    sessionId: boundSessionId,
                    generation: state.transitionCoordinator.generation,
                    mode: 'live',
                });
                return;
            }
            state.native.pushEvents(batch);
            const maxActivitySeq = activitySeqs.length > 0 ? Math.max(...activitySeqs) : undefined;
            recordSessionSeen(ctx, state, logger, {
                status: 'delivered',
                sessionId: boundSessionId,
                generation: state.transitionCoordinator.generation,
                mode: 'live',
                ...(maxActivitySeq === undefined ? {} : { maxActivitySeq }),
            });
        }, config.batchDelayMs, logger);
    }
    const batcher = entry.batcher;
    // DSH Inbox is the authoritative pending queue after handoff. These
    // listeners only refresh a presentation snapshot and forget optional local
    // metadata after claim/discard; they never mutate Session Log state.
    // 观察面 —— 非 durable 队列视图是当前窗口呈现；切走卸下、
    // 重绑重装（重装前先卸旧，零泄漏）。
    const projection = entry.queueProjection;
    const observing = (source) => source === agent && !state.disposed && !state.sideParent?.disposed
        && currentLiveEntryOf(state) === entry && entry.disposeQueueWatch === stopObserving;
    const stopClaims = projection.watchClaims(() => {
        if (observing(agent))
            pushQueueSnapshot(state);
    });
    const queueDisposers = [
        ctx.on('agent/inbox/inserted', (payload) => {
            if (!observing(payload.agent))
                return;
            projection.inserted(agent, payload.message.id);
            pushQueueSnapshot(state);
        }),
        ctx.on('agent/inbox/claimed', (payload) => {
            if (!observing(payload.agent))
                return;
            const id = messageId(payload.message);
            if (id !== undefined) {
                projection.settledDispatch(agent, id);
                projection.noteClaim(id, payload.message);
            }
            pushQueueSnapshot(state);
        }),
        ctx.on('agent/inbox/discarded', (payload) => {
            if (!observing(payload.agent))
                return;
            const id = messageId(payload.message);
            if (id !== undefined) {
                projection.discard(id, payload.message);
                // replace() has already committed both sides of the splice. Publish
                // only the subsequent insertion when it preserves the identity.
                if (agent.inbox?.nextTurn.some(row => row.id === id) || agent.inbox?.nextStep.some(row => row.id === id))
                    return;
            }
            pushQueueSnapshot(state);
        }),
        ctx.on('agent/status', (payload) => {
            if (!observing(payload.agent))
                return;
            pushQueueSnapshot(state);
        }),
    ];
    function stopObserving() {
        stopClaims();
        for (const dispose of queueDisposers)
            dispose();
    }
    entry.disposeQueueWatch = stopObserving;
    // Live subscription, filtered to the EXACT agent/session (never cross-stream).
    // 随条目存活面只装一次（切走保留——后台事件继续按会话入账，
    // 由 batcher sink 的窗口门挡住投屏）。条目字段现读（不得读平面镜像——后台
    // 条目的事件不得触碰当前窗口的镜像）。
    //
    // `rebindActive` covers only the lineage-read await before the replay snapshot
    // above. An event appended in that window is in the snapshot, so the listener
    // must not also live-deliver it. `inputStopped` is an input freeze, not a
    // projection stop: durable events for the current or a background session are
    // still folded/accounted during a transition window.
    const handleLiveSessionEvent = (session, event) => {
        if (liveTableOf(state).get(chatSessionId) !== entry)
            return;
        // Deferred notifications may now be covered by a rebind's replay.
        // Ignore them before touching turn admission or request state.
        const expected = sessionWatermark(state, chatSessionId) + 1;
        if (event.seq < expected) {
            logger.warn(`[dsh-build-tui] duplicate seq ${event.seq} (expected ${expected}), skipped`);
            return;
        }
        if (event.type === 'turn/start') {
            entry.submitLane.turnStarted(agent);
            if (isWindowEntry(state, entry))
                pushQueueSnapshot(state);
        }
        const recordedId = event.type === 'user/message' ? messageId(event.data) : undefined;
        if (recordedId && projection.uncertainDispatch(agent, recordedId)) {
            projection.settledDispatch(agent, recordedId);
            if (isWindowEntry(state, entry))
                pushQueueSnapshot(state);
        }
        // the catalog identity is (composed preset, effective cwd), so
        // both axes invalidate through the existing public session-event
        // consumption (no disk watcher): a same-Agent cwd change, and the
        // `/preset` switch that composes a new preset revision in place
        // (TUI appends `agent-preset/selected`). The bridge clears old rows and
        // rejects any in-flight old-identity result. This runs even during an
        // input freeze so a stale catalog cannot survive the rebind window.
        if (event.type === 'working-directory/change'
            || event.type === 'agent-preset/selected') {
            entry.commandBridge?.invalidateSkillCatalog();
        }
        if (state.sideParent && commandsRegistry && (event.type === 'turn/start' || event.type === 'turn/end' || event.type === 'tool/call')) {
            queueMicrotask(() => {
                if (!state.disposed && isWindowEntry(state, entry))
                    entry.commandBridge?.refresh({ commands: commandsRegistry }, agent);
            });
        }
        if (event.type === 'turn/start' || event.type === 'agent-preset/selected') {
            void pushAgentPreset(ctx, state, agent);
            if (event.type === 'agent-preset/selected' && isWindowEntry(state, entry)) {
                if (commandsRegistry !== undefined)
                    entry.commandBridge?.refresh({ commands: commandsRegistry }, agent);
            }
        }
        // Phase 2 runtime 快照 lane：喂 live 事件（turn 边界跟踪 + refresh）。
        // 传事件自身会话：后台条目的事件不得用当前窗口身份折 provenance；输入
        // 冻结不是投影停止，durable 事件仍按本条目会话入账。
        entry.snapshotBuilder?.onEvent(event, session);
        entry.questionBridge?.onEvent(event);
        // Seq bookkeeping: durable events are never dropped. A gap in the live
        // firehose (in-process it should never happen) logs loudly, sets the
        // resync-requested flag, and is surfaced to Rust as a control event.
        // 水位读写走按会话账（本绑定自己的账目）—— 保活后
        // 两个并存绑定各记各的，互不抑制；`lastSeq` 镜像仅当前窗口锁步。
        const entryBatcher = entry.batcher;
        const entryProjector = entry.projector;
        if (entryBatcher === null || entryProjector === null)
            return;
        if (event.seq !== expected) {
            state.resyncRequested = true;
            logger.error(`[dsh-build-tui] SEQ GAP: expected ${expected}, got ${event.seq} — durable events missed; resync-requested flag set`);
            // Rebuild only the missing suffix from the Session Log. The log remains
            // the sole message authority; this control envelope is transport
            // recovery, not a second state store. A fresh projector avoids replaying
            // partial chunk state into the live projector's assembler.
            // resync 重投覆盖 [expected, 当前 seq] 的卷 —— 合格活动随批记入
            // 水位标签（该批 delivered 时一并推进）。同一次整卷快照同时重种缓存
            // provenance：序号断裂后无法再与权威 fold 对账，必须从日志重放。
            const resyncLog = agent.session.snapshotEvents();
            // A gap may have dropped job/tool classification inputs: rebuild the
            // tracker from the same authoritative replay the projector rehydrates
            // from, instead of carrying a stale origin into the resumed snapshot.
            entry.workSurfaces?.reseed(String(agent.session.id), resyncLog);
            const resyncActivity = maxActivitySeqOf(resyncLog.filter((candidate) => candidate.seq >= expected));
            const window = state.deliveredWindow;
            if (window?.instance === entry.instance) {
                entryBatcher.push(buildResyncEvent(agent.session, entry.toolPresenter, {
                    window, fromSeq: expected, origin: 'host-gap', log: resyncLog,
                }), resyncActivity);
            }
            entry.snapshotBuilder?.seedUsageCacheProvenance(agent.session, resyncLog);
            // Rehydrate the live projector from the authoritative prefix so future
            // chunks do not append to an assembler that contained pre-gap state.
            // The current event is projected exactly once below.
            const rehydrated = new PresentationProjector(chatSessionId, agent.session);
            rehydrated.fold(resyncLog.filter((candidate) => candidate.seq < event.seq), entry.toolPresenter ?? undefined);
            entry.projector = rehydrated;
        }
        advanceSessionWatermark(state, chatSessionId, event.seq);
        const liveProjector = entry.projector;
        const projected = liveProjector.project(event, entry.toolPresenter ?? undefined);
        // 合格活动（白名单）随投影入批时登记源 seq —— 窗口 delivered
        // 时取 max 作 maxActivitySeq 推进水位；不合格事件（system/plugin 载体/
        // 边界标记）不登记。
        entryBatcher.push(projected, isEligibleActivityEvent(event) ? event.seq : undefined);
        // Host-facts (MAJOR-1 fix): an `image/offload` that landed
        // after its target user message was already projected queues a deferred
        // read-only placeholder update (live path only — replay folds mark
        // inline). Drain it right after the triggering projection so the settled
        // user bubble matches the cold-replay shape.
        for (const update of liveProjector.drainDeferredUserUpdates()) {
            entryBatcher.push(update);
        }
    };
    if (entry.disposeListener === null) {
        const deferred = [];
        entry.disposeListener = ctx.on('session/event', (session, event) => {
            if (session !== agent.session)
                return; // exact-agent filter
            if (state.disposed)
                return;
            // Covered by the replay snapshot taken after the bind's only await.
            if (entry.rebindActive)
                return;
            // Optional permission presets extend the host's core event union.
            const type = event.type;
            if (type === 'model/selection' || type === 'permission/preset') {
                // The host updates its session projection synchronously after append.
                const applied = entry.modelSelectionAppliedIntent;
                queueMicrotask(() => {
                    if (entry !== currentLiveEntryOf(state) || state.disposed || entry.rebindActive || entry.disposeListener === null)
                        return;
                    refreshAuxiliaryPanel(state, null);
                    if (event.type !== 'model/selection' || entry.modelSelectionAppliedIntent !== applied)
                        return;
                    refreshModelPanel(ctx, state, null);
                    const selected = agent.model.current();
                    if (selected)
                        void pushModelDetail(ctx, state, selected.provider, selected.model);
                });
            }
            // The recorder publishes the summary just after append returns. Keep
            // synchronous followers in sequence until that stack has unwound.
            if (deferred.length || event.type === 'workspace/changes') {
                deferred.push(event);
                if (deferred.length === 1)
                    queueMicrotask(() => {
                        for (const next of deferred.splice(0)) {
                            if (state.disposed || entry.rebindActive || entry.disposeListener === null)
                                return;
                            handleLiveSessionEvent(session, next);
                        }
                    });
                return;
            }
            handleLiveSessionEvent(session, event);
        });
    }
    // DSH 0.1.5 live assistant stream. The host publishes provider chunks on the
    // process-local `agent/assistant-stream` bus event instead of appending
    // `assistant/chunk` log events, so this is the ONLY source of incremental
    // assistant text. Dispatch is agent-scope filtered, but the exact-agent check
    // stays (never cross-stream). Each frame re-projects the whole live block
    // (`transient: true`, seq = current durable watermark) into the delta tier —
    // never into the durable seq chain.
    // 随条目存活面只装一次；投影/批走条目字段。
    if (entry.disposeStreamWatch === null) {
        entry.disposeStreamWatch = ctx.on('agent/assistant-stream', (payload) => {
            if (payload.agent !== agent)
                return; // exact-agent filter
            // Transient frames are not durable and must not be projected before the
            // rebind reset lands. A frame dropped in this window is NOT replayed:
            // `chunk` is a token-level delta, not a full-text snapshot, and the
            // rebuilt projector only knows the attempt opened by a `start`. If that
            // `start` was dropped, later chunks project nothing until the next
            // attempt's `start` or the durable assistant settlement renders the
            // full text (the known busy-switch gap).
            if (state.disposed || entry.rebindActive)
                return;
            const frame = payload.frame;
            // The projector owns the frame vocabulary: `start` opens/resets the live
            // block, `chunk` re-projects its FULL text, `end` closes it (clearing the
            // live key so a later bare `chunk` cannot resurrect a settled attempt) and
            // renders nothing. Do NOT short-circuit frame types here: the durable
            // settlement (`assistant/message` / `assistant/attempt`) is already appended
            // before these notifications and is what commits the text.
            const entryBatcher = entry.batcher;
            const entryProjector = entry.projector;
            if (entryBatcher === null || entryProjector === null)
                return;
            const projected = entryProjector.projectAssistantStreamFrame(frame, sessionWatermark(state, chatSessionId));
            if (projected !== null)
                entryBatcher.push(projected);
        });
    }
    entry.disposeAdaptersWatch?.();
    entry.disposeAdaptersWatch = watchModelCatalog(ctx, state);
    // 进程级权限目录热变化 →
    // 环数据面重推（下一轮 Shift+Tab 停靠点即时正确 + 危险确认门的 catalog
    // 代际推进）+ 快照刷新（composer 常驻权限徽标跟随；catalog 收缩/扩张可能
    // 改变 `current` 的解析结果）。事件名未注册于官方 bus 类型面，按既有
    // `as never` 模式注入（只订阅 + 推 presentation control，不改
    // 服务）。安装时捕获表面所有权（模式）—— rebind 后
    // 迟到的目录通知不得为新会话推进代际/重推环。
    // 观察面 —— 同 adapters watch。
    entry.disposePermissionCatalogWatch?.();
    const catalogWatchOwnership = captureChatSurfaceOwnership(state);
    entry.disposePermissionCatalogWatch = ctx.on('permission-presets/catalog-changed', (() => {
        if (!chatSurfaceOwnershipHeld(state, catalogWatchOwnership))
            return;
        refreshPermissionCatalogSurfaces(ctx, state);
        refreshAuxiliaryPanel(state, null);
    }));
    // Start the TUI (native may be null in degraded mode), or hand the folded
    // history to the already-running picker TUI (control tier delivers
    // `chat_start` first, then the durable events — one drain).
    if (state.native === null) {
        logger.error('[dsh-build-tui] TUI not started (native binding unavailable) — plugin remains in degraded mode');
        unwindCreatedEntry();
        return false;
    }
    // Both TUI-start branches deliver their branch-specific reset/replay or
    // chat_start first, then converge on this one tail. Order is the actual
    // source order: model_detail → permission ring → log → replay receipt →
    // pending-question repush → settings/queue/status/work-surface tail.
    const finishBind = (logLine) => {
        // Installation can publish before this entry owns the terminal.
        if (entry.commandBridge && commandsRegistry) {
            entry.commandBridge.refresh({ commands: commandsRegistry }, agent);
            entry.commandBridge.refreshSkills();
        }
        // chat 入口即推一次 model_detail（current 精确路由 + capability）。
        const cur = agent.model.current();
        if (cur !== undefined)
            void pushModelDetail(ctx, state, cur.provider, cur.model);
        // 权限环补推：本路径的 `session_reset` 已让
        // Rust 清掉会话派生的旧环，不补推则 Shift+Tab 循环在进程内切换后失灵
        // 服务缺失静默跳过。
        const presets = buildPermissionPresetsEvent(ctx, state);
        if (presets !== null)
            pushControlNew(state, presets);
        logger.info(logLine);
        if (firstBind) {
            const deliveries = shellDeliveries(replaySourceEvents, agent.session.inheritedEventCount, agent.inbox);
            if (deliveries.size) {
                const counts = { queued: 0, claimed: 0, withdrawn: 0, unknown: 0 };
                for (const status of deliveries.values())
                    counts[status]++;
                pushCommandResult(state, t('shell.delivery', counts), counts.unknown ? 'warning' : 'success');
            }
        }
        // Initial Phase 2 config control events (display_config + status_config).
        recomputeSettings();
        reconcileWindow(state, entry, replaySourceEvents);
        void pushAgentPreset(ctx, state, agent);
        startWorkSurfaces(state, entry, agent, logger, ctx);
        advanceSessionWatermark(state, chatSessionId, replayMaxSeq);
        recordReplayDelivery();
        if (opts?.delivery)
            opts.delivery.stage = 'published';
        // Unit 5B: this bind just produced the settled replay frames for the
        // session's current physical revision, which is exactly what a later cold
        // open of that revision should paint first. Refresh the disposable tail
        // checkpoint (never awaited, never on the bind's critical path). The
        // live session is passed so the writer consumes the host's durability
        // proof — buffered-only rows are never stamped with the disk identity.
        void refreshViewportCheckpoint(ctx, chatSessionId, initialEvents, checkpointObservedKey, agent.session, () => !state.disposed && state.deliveredWindow === candidate && currentLiveEntryOf(state) === entry);
    };
    if (tuiAlreadyStarted) {
        try {
            // the in-process rebind path (fork/rewind) MUST emit a `session_reset`
            // control BEFORE the child's initial events so Rust clears all
            // session-derived state. The same `pushEvents` batch carries the reset +
            // initial events + chat_start; Rust's ingress drains control tier first
            // (reset applies), then the durable events rebuild the child prefix.
            //
            // The picker→chat first entry (startup) also goes through this branch,
            // where the model was just created fresh — the reset is a harmless
            // no-op on an already-empty model (all fields already at defaults).
            const { generation } = candidate;
            // 会话重绑（fork/rewind/resume/new 的 session_reset）
            // 结束旧的 `/resume` 打开寿命 —— Rust 清掉全部浮层，TS 释放呈现
            // snapshot 并 abort 在飞搜索，迟到的动作/回推自此被拒（不重开面板）。
            releaseResumeSnapshot(state);
            releaseWorkspace(state);
            // Control tier first (reset → resolved config → chat_start); the durable
            // replay follows through the dedicated history-batch transport when the
            // log is large enough to have overflowed the live ring.
            const transport = deliverReplayBatch(state, { sessionId: chatSessionId, generation }, [
                sessionResetEvent(chatSessionId, generation, {
                    instance: entry.instance,
                    liveInstances: [...liveTableOf(state).values()].map(live => live.instance),
                    sessionSwitch: opts?.sessionSwitch === true,
                    draftPrefill: opts?.draftPrefill,
                    resumeRequestId: opts?.resumeRequestId,
                }),
                // resolved display/status config FIRST, before the durable replay.
                // The control tier drains before durable events, so every replay/live
                // Minimal commit in this bind uses the resolved items (no default-
                // visibility commit that a later config would make unretractable).
                ...configControlEvents(state, chatSessionId),
                chatStartEvent(chatSessionId, agent.session.header.cwd, attachmentImageLimits(ctx.get('attachments')), lineage, resolveStartupScreenModePayload(state),
                // 当前会话标题（退出摘要面）。
                latestSessionTitle(agent.session.snapshotEvents()), opts?.branchSource, replayThroughSeq, generation, entry.instance, !state.sideParent && canFork(ctx, entry.session.id)),
            ], initialEvents, logger, opts?.delivery);
            publishWindow();
            finishBind(`[dsh-build-tui] chat started with ${initialEvents.length} initial events (session_reset g${generation})`);
            if (transport !== 'direct') {
                logger.info(`[dsh-build-tui] history replay delivered via ${transport} (${initialEvents.length} events)`);
            }
        }
        catch (error) {
            logger.error(`[dsh-build-tui] chat-start pushEvents failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}`);
            throw error;
        }
        return true;
    }
    // check this replay's transport requirement BEFORE taking the console
    // or starting the TUI. An oversized replay cannot fit the bounded live ring;
    // on a binding without the dedicated history transport it can never be
    // delivered, so a clean refusal here beats starting a TUI that would have to
    // be torn down again.
    const replayEndSeq = initialEvents.reduce((max, event) => (event.seq !== RESYNC_CONTROL_SEQ && event.seq > max ? event.seq : max), 0);
    if (initialEvents.length > HISTORY_BATCH_THRESHOLD && replayEndSeq !== 0
        && historyBatchTransport(state.native) === null) {
        logger.error(`[dsh-build-tui] cannot start: history replay of ${initialEvents.length} events exceeds the live-ring transport and the native history transport is unavailable`);
        unwindCreatedEntry();
        return false;
    }
    try {
        // 先接管 console，再让 Rust 进入 raw mode —— 持屏期间宿主任何
        // console 写都进诊断文件，绝不落到 composer 行。
        installConsoleCapture(state);
        state.native.startTui({
            // same config-before-replay ordering on the direct-start path. The
            // ingress drains the control tier first, then the durable replay (via the
            // dedicated history-batch transport when the log is large).
            initialEvents: [
                chatStartEvent(chatSessionId, agent.session.header.cwd, attachmentImageLimits(ctx.get('attachments')), lineage, resolveStartupScreenModePayload(state), latestSessionTitle(agent.session.snapshotEvents()), undefined, replayThroughSeq, candidate.generation, entry.instance, !state.sideParent && canFork(ctx, entry.session.id)),
                ...configControlEvents(state, chatSessionId),
            ],
            onAction: callbacks.onAction,
        });
        state.tuiReady = true;
        deliverReplayBatch(state, { sessionId: chatSessionId, generation: candidate.generation }, [], initialEvents, logger);
        // publish only after the replay is accepted. `chat_start` in the
        // start payload already announced the window to ingress, so begin does not
        // depend on this publication. A refused/failed seal must leave both
        // `deliveredWindow` and the session watermark untouched.
        publishWindow();
        finishBind(`[dsh-build-tui] TUI started with ${initialEvents.length} initial events`);
        return true;
    }
    catch (error) {
        // startTui may have SUCCEEDED before this failure (a refused or
        // failed replay delivery). Unwind the whole binding: the native thread,
        // the ready gate and the console must not survive a failed entry — a
        // half-started TUI holding the real terminal is not a state the bootstrap
        // can recover from.
        releaseConsoleCapture(state);
        state.tuiReady = false;
        try {
            state.native?.dispose();
        }
        catch (disposeError) {
            logger.error(`[dsh-build-tui] native dispose after failed start: ${disposeError instanceof Error ? disposeError.message : String(disposeError)}`);
        }
        unwindCreatedEntry();
        logger.error(`[dsh-build-tui] startTui failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}`);
        return false;
    }
}
/**
 * Delivers one bind's replay batch to the running TUI.
 *
 * Small bindings keep the single `pushEvents` call. A large replay (the 8k/16k
 * logs that exceeded the live 4,096 durable ring and forced an overflow resync)
 * goes through the dedicated `(sessionId, generation)` history-batch transport
 * instead: control tier first (reset → resolved config → chat_start), then the
 * durable replay in chunks that bypass the live ring, then one explicit seal.
 *
 * a refused begin/chunk/seal is NEVER treated as success. The delivery
 * is retried once as a clean full replay through the SAME transport; if that
 * also fails an error is thrown so the caller cannot publish a window or
 * advance the unread watermark for a replay the user never received. An
 * oversized replay is never jammed into a single bounded ring push.
 *
 * @returns the transport used, for the binding's log line and receipts.
 */
export function deliverReplayBatch(state, window, controls, replay, logger, delivery) {
    const native = state.native;
    const history = historyBatchTransport(native);
    const endSeq = replay.reduce((max, event) => (event.seq !== RESYNC_CONTROL_SEQ && event.seq > max ? event.seq : max), 0);
    if (replay.length <= HISTORY_BATCH_THRESHOLD || endSeq === 0) {
        native.pushEvents([...controls, ...replay]);
        if (delivery)
            delivery.stage = 'sealed';
        return 'direct';
    }
    if (history === null) {
        // A large replay cannot fit the bounded live ring. Refuse instead of
        // silently overflowing it (which requests a full resync and replays twice).
        throw new Error(`history replay of ${replay.length} events exceeds the live-ring transport and the native history transport is unavailable`);
    }
    const fullDigest = prefixDigest(replay, endSeq);
    // Unit 4: a warm switch-back to a session this process already folded may
    // send ONLY `seq > appliedSeq`. The Rust TUI claims the cached pure prefix
    // atomically at begin and replays this suffix.
    const checkpoint = warmPrefixFor(history, window, endSeq, replay);
    const delta = checkpoint === undefined
        ? replay
        : replay.filter((event) => event.seq === RESYNC_CONTROL_SEQ || event.seq > checkpoint);
    const baseDigest = checkpoint === undefined ? fullDigest : prefixDigest(replay, checkpoint);
    history.cancel();
    const first = deliverHistoryBatch(native, history, window, controls, endSeq, delta, checkpoint, baseDigest, fullDigest, delivery);
    if (first === 'sealed') {
        return checkpoint === undefined ? 'history-batch' : 'history-batch-delta';
    }
    logger.warn(`[dsh-build-tui] history batch refused (${first}); retrying the full replay through the same transport`);
    const retry = deliverHistoryBatch(native, history, window, controls, endSeq, replay, undefined, fullDigest, fullDigest, delivery);
    if (retry === 'sealed')
        return 'history-batch';
    throw new Error(`history replay delivery failed after a full-replay retry (${retry})`);
}
/**
 * Drive one begin → chunks → seal attempt. Any refusal cancels the open batch
 * so a partial replay can never seal.
 */
function deliverHistoryBatch(native, history, window, controls, endSeq, frames, deltaFrom, verifyDigest, storedDigest, delivery) {
    native.pushEvents(controls);
    if (delivery)
        delivery.stage = 'bound';
    let sealed = false;
    try {
        const begun = history.begin(window, endSeq, deltaFrom, verifyDigest, HISTORY_PROJECTION_VERSION, storedDigest);
        if (begun !== 'begun')
            return begun;
        for (let offset = 0; offset < frames.length; offset += HISTORY_BATCH_CHUNK) {
            const chunk = frames.slice(offset, offset + HISTORY_BATCH_CHUNK);
            const outcome = history.pushChunk(window, chunk);
            if (outcome !== 'chunk-accepted')
                return outcome;
        }
        const result = history.seal(window);
        sealed = result === 'sealed';
        if (sealed && delivery)
            delivery.stage = 'sealed';
        return result;
    }
    finally {
        if (!sealed)
            history.cancel();
    }
}
/**
 * The proven warm prefix for this exact replay, or `undefined`.
 *
 * A hit requires ALL of:
 *  1. the cache holds `(sessionId, appliedSeq, digest, projectionVersion)` and
 *     `latestSeq >= appliedSeq` (Rust checks truncation);
 *  2. the host digest of the replay prefix equals the cached digest and the
 *     projection version matches;
 *  3. no suffix frame retroactively rewrites an earlier row;
 *  4. the replay still carries that exact boundary event.
 * Anything else invalidates the entry and sends the full replay.
 */
function warmPrefixFor(history, window, latestSeq, replay) {
    const hit = history.prefix(window, latestSeq);
    if (hit === null || hit === undefined)
        return undefined;
    const applied = hit.appliedSeq;
    // Rust already refuses a truncated prefix and an absent entry. These checks
    // only reject a probe that could not describe a usable suffix.
    if (!Number.isSafeInteger(applied) || applied <= 0 || applied > latestSeq)
        return undefined;
    if (hit.projectionVersion !== HISTORY_PROJECTION_VERSION
        || typeof hit.digest !== 'string'
        || hit.digest.length === 0
        || prefixDigest(replay, applied) !== hit.digest
        || prefixAffectedBySuffix(replay, applied)) {
        history.invalidate(window);
        return undefined;
    }
    const boundary = replay.find((event) => event.seq === hit.anchorSeq);
    if (boundary === undefined
        || boundary.kind !== hit.anchorKind
        || (boundary.time ?? null) !== (hit.anchorTime ?? null)) {
        history.invalidate(window);
        return undefined;
    }
    return applied;
}
/**
 * Replay events above this count travel through the dedicated history-batch
 * transport. Below it the single `pushEvents` call is already comfortably
 * inside the 4,096 live durable ring.
 */
/** The replay size above which delivery must use the dedicated history transport. */
export const HISTORY_BATCH_THRESHOLD = 2048;
/** Frames per history-batch chunk (bounded napi conversion per crossing). */
const HISTORY_BATCH_CHUNK = 512;
/** Ordinary new/claim first screen only; explicit config resume keeps its existing policy. */
export async function enterStartupSession(ctx, config, state, logger, handle) {
    const entered = await enterChat(ctx, config, state, logger, handle, false);
    if (entered) {
        recordSessionOpened(state, logger, {
            status: 'committed', targetSessionId: String(handle.agent.session.id),
            generation: state.transitionCoordinator.generation, entry: 'startup',
        });
    }
    return entered;
}
/** A bootstrap that lost the disposal race must release its just-created agent. */
async function disposeLateBootstrapHandle(handle, state, logger) {
    const session = handle.agent.session;
    try {
        handle.agent.cancel({ kind: 'disposed' });
        await handle.agent.whenIdle();
    }
    catch (error) {
        logger.warn(`[dsh-build-tui] late bootstrap cancel failed: ${error instanceof Error ? error.message : String(error)}`);
    }
    try {
        await handle.dispose();
    }
    catch (error) {
        logger.warn(`[dsh-build-tui] late bootstrap dispose failed: ${error instanceof Error ? error.message : String(error)}`);
    }
    try {
        await state.sessions?.flush(session);
        await state.sessionPersistence?.flush();
    }
    catch (error) {
        logger.warn(`[dsh-build-tui] late bootstrap flush failed: ${error instanceof Error ? error.message : String(error)}`);
    }
}
/** Async bootstrap: services → native → direct agent → fold → TUI → live. */
export async function bootstrap(ctx, config, state, logger) {
    if (state.presentEnabled === undefined && ctx.get('workingDirectory') !== undefined && ctx.get('fs') !== undefined) {
        state.presentEnabled = config.presentEnabled?.get() ?? true;
    }
    installTurnChanges(ctx);
    const account = ctx.get('deepseekAccount');
    if (state.accountBalance === undefined && typeof account?.getBalance === 'function') {
        state.accountBalance = new AccountBalance(account, () => {
            void currentLiveEntryOf(state)?.snapshotBuilder?.refresh();
        });
    }
    const agents = ctx.get('agents');
    const sessions = ctx.get('sessions');
    if (agents === undefined || sessions === undefined) {
        logger.error('[dsh-build-tui] bootstrap aborted: required services agents/sessions not present');
        return;
    }
    state.sessions = sessions;
    state.sessionPersistence = ctx.get('sessionPersistence') ?? null;
    const args = ctx.get('cmdlineArgs');
    const requestedSession = explicitResume(args?.get() ?? [], ctx.get('profileContext')?.name);
    // Native binding first: load (or loudly fail) before events start flowing.
    if (state.disposed)
        return;
    state.native = loadNativeBinding(logger);
    if (state.disposed)
        return;
    // Optional-service presence, logged once at boot: `ctx.get` is duck-typed and
    // silently `undefined` when a bundle row is missing, so the PTY probe can
    // turn "the patch row resolved" into an observable fact instead of a guess.
    logger.info(`[dsh-build-tui] optional services: workspaceRegistry=${ctx.get('workspaceRegistry') === undefined ? 'absent' : 'present'} sessionQuery=${ctx.get('sessionQuery') === undefined ? 'absent' : 'present'}`);
    // （三）: the startup session behaviour is resolved
    // BEFORE any agent is created. At 0.1.7-rc.2 the user layer is the plugin's
    // own resolved volatile config (`liveSettingsOf` — no registration step and
    // no `ctx.settings.get`); the chain is defaults < resolved(base+user) <
    // project (<cwd>/.dsh-build/settings.yaml), with no session layer (it cannot
    // exist before the first session).
    const startupSetting = resolveStartupSessionAtBoot(config, process.cwd(), logger);
    state.sessionStartupEffective = startupSetting;
    const plan = planStartupSession({
        resumeSessionId: requestedSession ?? config.resumeSessionId,
        sessionStartup: startupSetting,
    });
    if (state.disposed)
        return;
    if (plan.kind === 'resume') {
        const handle = await (async () => {
            await verifyExplicitResume(ctx, plan.sessionId);
            const matches = () => config.workspaceId === undefined
                || directWorkspace(ctx, SessionId(plan.sessionId))?.id === config.workspaceId;
            if (!matches())
                throw new Error(t('fork.workspace_changed'));
            const resumed = await createOrResumeAgent(ctx, config, logger, plan.sessionId);
            try {
                if (!matches())
                    throw new Error(t('fork.workspace_changed'));
                return resumed;
            }
            catch (cause) {
                await resumed.dispose();
                throw cause;
            }
        })().catch((error) => {
            throw new Error(`Cannot resume session ${JSON.stringify(plan.sessionId)}: ${error instanceof Error ? error.message : String(error)}`, { cause: error });
        });
        if (state.disposed) {
            await disposeLateBootstrapHandle(handle, state, logger);
            return;
        }
        // a refused entry (e.g. an oversized replay on a binding without the
        // history transport) must not leave the just-created agent behind.
        // enterChat unwound its TUI binding; release the handle like any other
        // bootstrap that cannot commit.
        const entered = await enterChat(ctx, config, state, logger, handle, false);
        if (!entered) {
            logger.error(`[dsh-build-tui] bootstrap entry refused for ${handle.agent.session.id}; releasing the bootstrap handle`);
            await disposeLateBootstrapHandle(handle, state, logger);
        }
    }
    else {
        const handle = await claimOrCreateAgent(ctx, config, state, logger, process.cwd(), startupSetting);
        if (state.disposed) {
            await disposeLateBootstrapHandle(handle, state, logger);
            return;
        }
        const entered = await enterStartupSession(ctx, config, state, logger, handle);
        if (!entered) {
            logger.error(`[dsh-build-tui] bootstrap entry refused for ${handle.agent.session.id}; releasing the bootstrap handle`);
            await disposeLateBootstrapHandle(handle, state, logger);
        }
    }
}
/**
 * Plugin entry. The end of apply() IS the activation point in this Cordis
 * fork (no `ready` event); the bootstrap is fire-and-forget because awaiting
 * `loader.await()` synchronously here would deadlock the Loader.
 */
//# sourceMappingURL=lifecycle.js.map