import { bootstrap, copyTextAndReport, enterChat } from './lifecycle.js';
import { NativeLoadError } from './native.js';
import { inWindowLocale } from './i18n.js';
import { disposeChatWindowForSwitch } from './runtime/live-entry.js';
import { installCommandFileReceipts } from './runtime/command-attachments.js';
import { name } from './identity.js';
import { clipboard } from './runtime/clipboard.js';
import { handleSelectionQuote } from './actions/composer.js';
import { dispatchAction } from './actions/dispatch.js';
import { runModelDirectSwitch, runEffortCommand, runThinkingCommand } from './actions/model.js';
import { teardown } from './runtime/teardown.js';

/**
 * dsh-build — Cordis bundle entry (composition root).
 *
 * Closed loop: Cordis session event → fold → in-process Rust binding
 * (startTui/pushEvents) → terminal; terminal input → TuiAction → agent
 * (submit/cancel) → DSH Agent → session event → Rust.
 *
 * Lifecycle (Reference/02 §7):
 *   mount → resolve services → create/resume ONE agent → fold session.snapshotEvents()
 *   into initialEvents (seq-ordered) → subscribe session/event filtered to the
 *   exact agent/session → batch live events → startTui. Disposal (fiber unload,
 *   SIGINT/SIGTERM/SIGHUP, or TUI quit): stop accepting input → cancel/wait
 *   the live agent → sessions.flush(session) → native.dispose() (Rust restores
 *   the terminal).
 *
 * Red lines honored: no HTTP/JSON-RPC/dsh web/dsh-headless (the `dsh` launcher
 * command itself is the sanctioned launcher); the session log is the only
 * authoritative message state (fold only, no second state); extension events
 * retain their original type and are never silently dropped.
 */

import { Context, FiberState, type Logger } from '@deepseek-ai/cordis';
import { ThemeSettingSchema } from "./config/theme.js";
import z from '@deepseek-ai/schemastery';
import { SideChats } from './runtime/side-chat.js';
import { UserTerminalBridge } from './runtime/user-terminal.js';
import { installUserTerminalTools } from './runtime/user-terminal-tools.js';
import { pushControlNew } from './runtime/session-startup.js';
import { SubmitLane } from './runtime/submit-lane.js';
import { AgentTransitionCoordinator } from './runtime/agent-transition.js';
import { SubmissionQueueProjection } from './runtime/submission-queue.js';
import type { PluginConfig, TuiAction } from './types.js';
import { DisplaySectionSchema, StatusSectionSchema, LanguageSettingSchema, StartupModeSettingSchema, JobOutputThrottleSettingSchema } from './config/schema.js';
import { ThinkingSetting } from './config/thinking-setting.js';

/**
 * `login` 归属标记段的 schema（形状单一来源在组合根——它只被
 * `Config` 消费，且 `src/config/schema.ts` 不在本切片改动白名单内）。
 * `autoProfiles` 是 `<pi-ai 目录 id> → true` 的字典；键存在即「该 provider
 * 的 profile `{}` 由登录自动启用写入」。值恒为 `true`（unset 即删键）。
 * volatile 直接带在本 schema 上（Config 处不得再 `.volatile()`——重复包裹
 * 抛 `volatile schema is already wrapped`）。
 *
 * 显式注解 `Schemastery<Record 形>`（全局命名空间类型）：不注解时 `z.dict`
 * 把 cosmokit 的 `Dict` 混进 `Config` 的推断类型，TS2742（不可命名——
 * cosmokit 只在宿主嵌套 node_modules 里可解析）。
 */
const LoginAttributionSchema: Schemastery<
  { autoProfiles?: Record<string, boolean> },
  { autoProfiles?: Record<string, boolean> },
  'volatile'
> = z.object({ autoProfiles: z.dict(z.boolean()) }).volatile();

// The `ctx.settings` accessor augmentation lives in the dsh-settings types
// (`configure({ auto: false })`).
import type {} from '@deepseek-ai/dsh-settings';
import { suppressHostAutoSettingsPage, UserSettingsLayer } from './config/user-settings.js';
import type { SessionListState } from './config/user-settings.js';
import { currentLiveEntryOf, installWindowReadViews } from './runtime/state.js';
import type { RuntimeState, RuntimeCallbacks, SessionPersistenceLike } from './runtime/state.js';
export { copyTextForUser, type CopyHostOptions } from './runtime/clipboard.js';
export {
    pushCommandResult,
} from './lifecycle.js';
export {
    buildDisplayPickerControlEvent,
    computeCurrentPermission,
    buildPermissionPickerEvent,
    buildPermissionPresetsEvent,
    buildResyncEvent,
    requestFileReferences,
} from './pickers.js';
export {
    projectionFor,
    cancelQueueItem,
    steerQueueItem,
    queueItemEditText,
    editQueueItem,
    syncQueueItemEdit,
    sendNowQueueItem,
    viewQueueItem,
    settleCancelQueueContinuation,
    currentQueueItems,
    resumeUnclaimedQueue,
    clearUnclaimedQueue,
} from './runtime/queue-actions.js';
export type {
    QueueDispatchResult,
    QueueEditSyncResult,
    ResumeUnclaimedResult,
    ClearUnclaimedResult,
} from './runtime/queue-actions.js';
export {
    ForkAdmission,
    ForkActionIdentity,
    admitForkBoundary,
    transitionToFork,
    logTransitionRollback,
    switchIntoSession,
} from './runtime/session-transition.js';
export {
    resolveStartupSessionSetting,
    resolveStartupSessionAtBoot,
    archivedSessionIdsOf,
    pinnedSessionIdsOf,
    planStartupSession,
    claimOrCreateAgent,
    newSessionFromCommand,
    bootstrapSeedSelection,
    createOrResumeAgent,
    chatStartEvent,
    sessionResetEvent,
} from './runtime/session-startup.js';
export type { RuntimeState } from './runtime/state.js';

/** Stable Cordis plugin name (also the logger name). */
export { name } from './identity.js';

/**
 * `/resume` 全文搜索的单页上限（官方 maxLimit=100；一屏会话列表够用）。
 *
 * `authorization`（login）：宿主 `dsh-base` 自 0.1.7-rc.2 起自带该行，
 * 本组合不需要 patch 行；这里只声明 inject 让插件在 seam 就绪后拿到
 * `ctx.authorization`（在 0.2.0-rc.2 上实测 `list` = 42 条）。
 */
export const inject = ['agents', 'sessions', 'sessionData', 'agentDefaultModel', 'settings', 'tools', 'userQuestions', 'authorization', 'terminalController'];

/**
 * Minimal config schema (composition `config` is the base). Schemastery object
 * keys are optional by default; `default()` supplies the batch window.
 *
 * DSH 0.1.7-rc.2 settings seam: the `.volatile()` fields are the plugin's
 * user-editable settings — the host projects them into forms, the user layer
 * lives in the active profile's patch for the `dsh-build` entry
 * (`ctx.settings.update(SETTINGS_NS, patch)`), and the Loader resolves each
 * volatile field to a live `Volatile` reference on the runtime config object
 * (see `PluginConfig`). The non-volatile keys stay composition-only: editing
 * them would remount the plugin, so they are not user settings.
 */
export const Config = z.object({
  // `missingSince` stays a reserved schema field with no writer: the approved
  // cleanup is the approximate timestamp rule and the
  // planner only reads it when present. Deleting leaves the Session Log alone.
  sessionList: (z.dict(z.object({
    lastOpenedAt: z.number().min(0).max(Number.MAX_SAFE_INTEGER).step(1),
    lastSeenSeq: z.number().min(-1).max(Number.MAX_SAFE_INTEGER).step(1),
    forkSourceId: z.string().min(1),
    missingSince: z.number().min(0).max(Number.MAX_SAFE_INTEGER).step(1),
  })).default({}) as Schemastery<SessionListState>).volatile(),
  resumeSessionId: z.string(),
  provider: z.string(),
  model: z.string(),
  // Keep transport batching below one visible TUI frame: a fast model still
  // gives the Rust renderer multiple opportunities to show live progress.
  batchDelayMs: z.number().min(1).default(16),
  showTool: z.boolean().volatile(),
  showThinking: z.boolean().volatile(),
  thinkingCollapsed: z.boolean().volatile(),
  showTurn: z.boolean().volatile(),
  showStep: z.boolean().volatile(),
  // Fullscreen two-column turn rail; persisted through the same volatile
  // flat-visibility settings path as thinkingCollapsed (opt-in, default false).
  showTimeline: z.boolean().volatile(),
  presentEnabled: z.boolean().default(true).volatile(),
  display: DisplaySectionSchema.volatile(),
  status: StatusSectionSchema.volatile(),
  // 界面语言（跟随系统 / 中文 / English）。
  language: LanguageSettingSchema.volatile(),
  theme: ThemeSettingSchema.volatile(),
  // 启动 screen mode（fullscreen/minimal/remember）。
  startupMode: StartupModeSettingSchema.volatile(),
  // 会话启动行为（claim/new）：bootstrap 在创建任何
  // agent 之前读取该层（live ref 上 `.get()` 即解析值），volatile 保证
  // user 层补写后无需重挂即可读。保持旧的 z.string() 组合层契约（读侧
  // normalizeSessionStartupSection 负责收敛非法值），不收紧为 union。
  sessionStartup: z.string().volatile(),
  // 后台任务输出通知节流（off|1s|3s|10s，默认 1s 由解析链给出）。
  jobOutputThrottle: JobOutputThrottleSettingSchema.volatile(),
  // （登录成功自动启用）：归属标记段——`login.autoProfiles.<pi-ai 目录 id>`
  // 记「该 provider 的 llm-pi-ai profile `{}` 是本插件的登录自动启用写的」，
  // /logout（登出回收）据此区分「我们写的 {}」与「用户手写的 profile」。
  // 它是机器记账面，不是用户设置：宿主 `ctx.settings.update` 只接受 volatile
  // 路径（isVolatilePath 任一祖先带 meta.volatile 即整棵子树可写，否则抛
  // `Config field … is not volatile`），所以整段必须 `.volatile()` 才写得进
  // user 层。无 default：unset 时继承层无该键 → 恰好删键（不清成 null）。
    // 读侧经 src/config/user-settings.ts 的读取辅助暴露；本段不进任何设置
    // 页（已抑制宿主自动页）。volatile 修饰已带在 LoginAttributionSchema
    // 上（与 display/status 段「组合根加 volatile」的惯例不同，见上注）。
    login: LoginAttributionSchema,
});

/** Bind process-level dispatch without making lifecycle import its composition root. */
export function composeRuntimeCallbacks(
  ctx: Context,
  config: PluginConfig,
  state: RuntimeState,
  logger: Logger,
): RuntimeCallbacks {
  return {
    onAction: (action) => handleAction(ctx, config, state, logger, action),
    modelDirectSwitch: (name, effort) => runModelDirectSwitch(ctx, state, logger, name, effort),
    effortCommand: (arg) => runEffortCommand(ctx, state, logger, arg),
    thinkingCommand: (mode) => runThinkingCommand(state, logger, mode),
  };
}

export function handleAction(
  ctx: Context,
  config: PluginConfig,
  state: RuntimeState,
  logger: Logger,
  action: TuiAction,
): void {
  if (action.type === 'terminal-copy-result') {
    clipboard.receive(state.native, action);
    return;
  }
  if (action.type === 'selection-copy') {
    inWindowLocale(state, () => copyTextAndReport(state, action));
    return;
  }
  state.callbacks ??= composeRuntimeCallbacks(ctx, config, state, logger);
  const agent = currentLiveEntryOf(state)?.handle?.agent ?? null;
  if (action.type === 'message-quote') {
    void handleSelectionQuote(state, agent, action).catch(() => {
      logger.warn('[dsh-build-tui] could not deliver quote receipt');
    });
    return;
  }
  if (action.sideWindow) {
    state.sideChats?.interact(agent, action, action.sideWindow);
    return;
  }
  inWindowLocale(state, () => dispatchAction(ctx, config, state, logger, action, agent));
}

function makeWindowState(thinkingSetting: RuntimeState['thinkingSetting']): RuntimeState {
  const state: RuntimeState = {
    disposed: false,
    teardownRun: null,
    bootstrapRun: null,
    sessionPersistence: null,
    persistenceLookup: null,
    inputStopped: false,
    resyncRequested: false,
    sessions: null,
    activeSessionId: null,
    native: null,
    consoleCapture: null,
    displayEffective: null,
    showTimelineEffective: null,
    statusEffective: null,
    languageEffective: null,
    startupModeEffective: null,
    sessionStartupEffective: null,
    jobOutputThrottleEffective: null,
    settingsScope: 'user',
    settingsRevision: 0,
    resumePickerRevision: 0,
    resumePickerFrameRevision: 0,
    resumePickerWatch: null,
    resumeSearch: null,
    lastScreenMode: null,
    thinkingDefault: 'auto',
    thinkingRevision: 0,
    thinkingSetting,
    restartBusy: false,
    inputLockRequestId: null,
    tuiReady: false,
    modelCatalogRevision: 0,
    permissionCatalogRevision: 0,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    transitionCoordinator: new AgentTransitionCoordinator(),
    deliveredWindow: null,
    session: null,
    handle: null,
    configStore: null,
    commandBridge: null,
    approvalAnswerer: null,
    questionBridge: null,
    snapshotBuilder: null,
    workSurfaces: null,
    disposeListener: null,
    disposeVisibilityWatch: null,
    disposeCommands: null,
    disposeSnapshotTimer: null,
    recomputeConfigs: null,
    batcher: null,
    lastSeq: -1,
  };
  installWindowReadViews(state);
  return state;
}

export function apply(ctx: Context, config: PluginConfig): void {
  // non-TTY environments fail fast — a one-line stderr
  // explanation and a non-zero exit, never a graceful headless fallback.
  if (process.stdout.isTTY !== true) {
    process.stderr.write(
      '[dsh-build-tui] error: the TUI requires a terminal (stdout is not a TTY). ' +
        'Run inside a terminal, a tmux pane, or an SSH session — failing fast (Phase 1 DEC-02).\n',
    );
    process.exit(1);
  }

  const logger = ctx.logger(name);
  installCommandFileReceipts(ctx);

  // 抑制宿主为本插件自动生成的设置页。一行策略，
  // 失败不阻塞启动（见 user-settings.ts 的策略注记）；disposer 随 effect
  // 在 fiber 卸载时恢复默认。
  ctx.effect(
    () => suppressHostAutoSettingsPage(ctx, logger),
    'dsh-build: suppress host auto-generated settings page (E3)',
  );

  const thinkingSetting = new ThinkingSetting(
    new UserSettingsLayer(ctx, config, logger),
    logger,
  );
  const state = makeWindowState(thinkingSetting);
  state.userTerminal = new UserTerminalBridge(
    ctx,
    event => pushControlNew(state, event),
    agent => !state.disposed && !state.inputStopped && state.tuiReady
      && currentLiveEntryOf(state)?.handle.agent === agent,
  );
  state.sideChats = new SideChats(ctx, config, state, logger, async (handle, publish) => {
    const pane = makeWindowState(thinkingSetting);
    pane.sideParent = state;
    pane.accountBalance = state.accountBalance;
    pane.tuiReady = true;
    pane.native = {
      pushEvents: publish,
      startTui() { throw new Error('Side conversation already has a terminal'); },
      dispose() {},
    };
    pane.callbacks = composeRuntimeCallbacks(ctx, config, pane, logger);
    try {
      await inWindowLocale(pane, () => enterChat(ctx, config, pane, logger, handle, true));
      return pane;
    } catch (error) {
      disposeChatWindowForSwitch(pane);
      throw error;
    }
  });
  installUserTerminalTools(ctx, state.userTerminal);
  thinkingSetting.setOnChange(() => currentLiveEntryOf(state)?.recomputeConfigs?.());

  state.callbacks = composeRuntimeCallbacks(ctx, config, state, logger);
  state.persistenceLookup = () => {
    try {
      return (ctx.get('sessionPersistence') as SessionPersistenceLike | undefined) ?? null;
    } catch {
      return null;
    }
  };

  ctx.effect(() => {
    // The launcher handles SIGINT and SIGTERM. Route hangups through its
    // shutdown controller on the Node event loop.
    const exit = ctx.get('appExit') as ((code: number) => void) | undefined;
    const onHangup = () => exit?.(0);
    if (exit) process.on('SIGHUP', onHangup);
    // A second interrupt or the launcher's timeout can cut short async teardown.
    const onExit = () => state.native?.dispose();
    process.once('exit', onExit);

    // Wait for the whole tree first (guarantees the agent-loop factory is
    // registered, mirroring dsh-headless).
    const loader = ctx.get('loader') as { await(): Promise<void> } | undefined;
    const boot = (): Promise<void> =>
      (loader !== undefined ? loader.await() : Promise.resolve()).then(() => bootstrap(ctx, config, state, logger));
    state.bootstrapRun = boot().catch((error) => {
      if (!(error instanceof NativeLoadError)) {
        logger.error(`[dsh-build-tui] bootstrap failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}`);
      }
      if (state.disposed) return;
      process.stderr.write(`[dsh-build-tui] ${error instanceof Error ? error.message : String(error)}\n`);
      if (exit === undefined) process.exitCode = 1;
      else exit(1);
    });
    void state.bootstrapRun;
    return () => {
      state.accountBalance?.dispose();
      return teardown(state, { kind: 'disposed' }, logger).finally(() => {
        // A plugin reload releases the hooks. During whole-app shutdown a
        // second hangup must not terminate Node while other plugins drain.
        if (ctx[Context.root].fiber.state === FiberState.UNLOADING) return;
        process.off('SIGHUP', onHangup);
        process.off('exit', onExit);
      });
    };
  }, 'dsh-build: bootstrap + teardown');

  logger.info('[dsh-build-tui] ready');

  // Whole-tree-settled probe (fire-and-forget; the hello bundle proved this pattern).
  const loader = ctx.get('loader') as { await(): Promise<void> } | undefined;
  if (loader !== undefined) {
    void loader
      .await()
      .then(() => {
        if (!state.disposed) logger.info('[dsh-build-tui] tree settled');
      })
      .catch(() => {});
  }
}
