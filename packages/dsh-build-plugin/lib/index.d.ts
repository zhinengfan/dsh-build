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
 *   launcher SIGINT/SIGTERM, or TUI quit): stop accepting input → cancel/wait
 *   the live agent → sessions.flush(session) → native.dispose() (Rust restores
 *   the terminal).
 *
 * Red lines honored: no HTTP/JSON-RPC/dsh web/dsh-headless (the `dsh` launcher
 * command itself is the sanctioned launcher); the session log is the only
 * authoritative message state (fold only, no second state); extension events
 * retain their original type and are never silently dropped.
 */
import type { Context, Logger } from '@deepseek-ai/cordis';
import z from '@deepseek-ai/schemastery';
import type { PluginConfig, TuiAction } from './types.js';
import type { SessionListState } from './config/user-settings.js';
import type { RuntimeState, RuntimeCallbacks } from './runtime/state.js';
export { copyTextForUser, type CopyHostOptions } from './runtime/clipboard.js';
export { pushCommandResult, } from './lifecycle.js';
export { buildDisplayPickerControlEvent, computeCurrentPermission, buildPermissionPickerEvent, buildPermissionPresetsEvent, buildResyncEvent, requestFileReferences, } from './pickers.js';
export { projectionFor, cancelQueueItem, steerQueueItem, queueItemEditText, editQueueItem, syncQueueItemEdit, sendNowQueueItem, viewQueueItem, settleCancelQueueContinuation, currentQueueItems, resumeUnclaimedQueue, clearUnclaimedQueue, } from './runtime/queue-actions.js';
export type { QueueDispatchResult, QueueEditSyncResult, ResumeUnclaimedResult, ClearUnclaimedResult, } from './runtime/queue-actions.js';
export { ForkAdmission, ForkActionIdentity, admitForkBoundary, transitionToFork, logTransitionRollback, switchIntoSession, } from './runtime/session-transition.js';
export { resolveStartupSessionSetting, resolveStartupSessionAtBoot, archivedSessionIdsOf, pinnedSessionIdsOf, planStartupSession, claimOrCreateAgent, newSessionFromCommand, bootstrapSeedSelection, createOrResumeAgent, chatStartEvent, sessionResetEvent, } from './runtime/session-startup.js';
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
export declare const inject: string[];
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
export declare const Config: z<Schemastery.ObjectS<NoInfer<{
    sessionList: z<NoInfer<SessionListState>, NoInfer<SessionListState>, "volatile">;
    resumeSessionId: z<string, string, "plain">;
    provider: z<string, string, "plain">;
    model: z<string, string, "plain">;
    batchDelayMs: z<number, number, "defined">;
    showTool: z<boolean, boolean, "volatile">;
    showThinking: z<boolean, boolean, "volatile">;
    thinkingCollapsed: z<boolean, boolean, "volatile">;
    showTurn: z<boolean, boolean, "volatile">;
    showStep: z<boolean, boolean, "volatile">;
    showTimeline: z<boolean, boolean, "volatile">;
    presentEnabled: z<boolean, boolean, "volatile-defined">;
    display: z<NoInfer<Schemastery.ObjectS<NoInfer<{
        preset: z<"debug" | "default" | "verbose" | "custom", "debug" | "default" | "verbose" | "custom", "plain">;
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
        overrides: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>>, NoInfer<Schemastery.ObjectT<NoInfer<{
        preset: z<"debug" | "default" | "verbose" | "custom", "debug" | "default" | "verbose" | "custom", "plain">;
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
        overrides: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>>, "volatile">;
    status: z<NoInfer<Schemastery.ObjectS<NoInfer<{
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>>, NoInfer<Schemastery.ObjectT<NoInfer<{
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>>, "volatile">;
    language: z<import("./i18n.js").LanguageSetting, import("./i18n.js").LanguageSetting, "volatile">;
    theme: z<"catppuccin" | "default-dark" | "gruvbox" | "nord" | "tokyo-night" | "solarized" | "terminal", "catppuccin" | "default-dark" | "gruvbox" | "nord" | "tokyo-night" | "solarized" | "terminal", "volatile">;
    startupMode: z<"fullscreen" | "minimal" | "remember", "fullscreen" | "minimal" | "remember", "volatile">;
    sessionStartup: z<string, string, "volatile">;
    jobOutputThrottle: z<"off" | "1s" | "3s" | "10s", "off" | "1s" | "3s" | "10s", "volatile">;
    login: Schemastery<{
        autoProfiles?: Record<string, boolean>;
    }, {
        autoProfiles?: Record<string, boolean>;
    }, "volatile">;
}>>, Schemastery.ObjectT<NoInfer<{
    sessionList: z<NoInfer<SessionListState>, NoInfer<SessionListState>, "volatile">;
    resumeSessionId: z<string, string, "plain">;
    provider: z<string, string, "plain">;
    model: z<string, string, "plain">;
    batchDelayMs: z<number, number, "defined">;
    showTool: z<boolean, boolean, "volatile">;
    showThinking: z<boolean, boolean, "volatile">;
    thinkingCollapsed: z<boolean, boolean, "volatile">;
    showTurn: z<boolean, boolean, "volatile">;
    showStep: z<boolean, boolean, "volatile">;
    showTimeline: z<boolean, boolean, "volatile">;
    presentEnabled: z<boolean, boolean, "volatile-defined">;
    display: z<NoInfer<Schemastery.ObjectS<NoInfer<{
        preset: z<"debug" | "default" | "verbose" | "custom", "debug" | "default" | "verbose" | "custom", "plain">;
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
        overrides: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>>, NoInfer<Schemastery.ObjectT<NoInfer<{
        preset: z<"debug" | "default" | "verbose" | "custom", "debug" | "default" | "verbose" | "custom", "plain">;
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
        overrides: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>>, "volatile">;
    status: z<NoInfer<Schemastery.ObjectS<NoInfer<{
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>>, NoInfer<Schemastery.ObjectT<NoInfer<{
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>>, "volatile">;
    language: z<import("./i18n.js").LanguageSetting, import("./i18n.js").LanguageSetting, "volatile">;
    theme: z<"catppuccin" | "default-dark" | "gruvbox" | "nord" | "tokyo-night" | "solarized" | "terminal", "catppuccin" | "default-dark" | "gruvbox" | "nord" | "tokyo-night" | "solarized" | "terminal", "volatile">;
    startupMode: z<"fullscreen" | "minimal" | "remember", "fullscreen" | "minimal" | "remember", "volatile">;
    sessionStartup: z<string, string, "volatile">;
    jobOutputThrottle: z<"off" | "1s" | "3s" | "10s", "off" | "1s" | "3s" | "10s", "volatile">;
    login: Schemastery<{
        autoProfiles?: Record<string, boolean>;
    }, {
        autoProfiles?: Record<string, boolean>;
    }, "volatile">;
}>>, "plain">;
/** Bind process-level dispatch without making lifecycle import its composition root. */
export declare function composeRuntimeCallbacks(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger): RuntimeCallbacks;
export declare function handleAction(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger, action: TuiAction): void;
export declare function apply(ctx: Context, config: PluginConfig): void;
