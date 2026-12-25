import type { PendingFork } from './agent-transition.js';
import type { Context, Logger } from '@deepseek-ai/cordis';
import { type Session, type SessionSeq } from '@deepseek-ai/dsh-session';
import { type AgentHandle, type ModelSelection } from '@deepseek-ai/dsh-agent';
import type { ImageLimitsPayload } from '../attachments.js';
import { type JsonValue, type PluginConfig, type PresentationEvent } from '../types.js';
import { type SessionStartupSetting } from '../config/schema.js';
import { GitInfoCache } from './git-info.js';
import { type RuntimeState } from './state.js';
export declare const gitInfoCache: GitInfoCache;
/** Resolve startup before the first agent exists. The user layer can be
 * the resolved plugin settings object or a bare startup value. */
export declare function resolveStartupSessionSetting(options: {
    base?: unknown;
    user?: unknown;
    project?: unknown;
}): SessionStartupSetting;
export declare function resolveStartupSessionAtBoot(config: PluginConfig, cwd: string, logger: Logger): SessionStartupSetting;
/** Explicit --resume or resumeSessionId takes precedence over automatic startup. */
export declare function planStartupSession(options: {
    resumeSessionId?: string;
    sessionStartup: SessionStartupSetting;
}): {
    kind: 'resume';
    sessionId: string;
} | {
    kind: 'claim';
} | {
    kind: 'create';
};
/** Explicit resume bypasses this path. Automatic startup tries each eligible
 * draft in LRU order and creates only after all candidates settled. */
export declare function claimOrCreateAgent(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger, cwd: string, mode: SessionStartupSetting): Promise<AgentHandle>;
export declare function gatherClaimCandidates(ctx: Context, state: RuntimeState, cwd: string, signal?: AbortSignal): Promise<{
    stillCurrent: () => Promise<boolean>;
    sessionId: string;
    cwd?: string;
    createdAt?: number;
    title?: string;
    draft?: boolean;
    archived?: boolean;
    pinned?: boolean;
    lastEventTime?: number;
    lastActivityTime?: number;
    inCurrentProject?: boolean;
    inCurrentWorktree?: boolean;
    worktreePath?: string;
    gitBranch?: string;
    gitStatus?: import("./resume-scope.js").ResumeGitStatus;
    snippet?: string;
    parentSession?: string;
    parentTitle?: string;
    depth?: number;
    childCount?: number;
    treeParentId?: string;
    lastOpenedAt?: number;
    subtreeLastOpenedAt?: number;
    unread?: boolean;
    unreadDescendantCount?: number;
    running?: boolean;
    waiting?: boolean;
}[]>;
/** /new and /clear keep a clean current draft. Pending model context,
 * including a Shell result waiting for the next prompt, belongs to its source. */
export declare function newSessionFromCommand(ctx: Context, config: PluginConfig, state: RuntimeState, logger: Logger): Promise<void>;
export declare function resolveStartupScreenModePayload(state: RuntimeState): 'fullscreen' | 'minimal' | undefined;
/**
 * Resolve the current session's fork lineage for the `chat_start` payload.
 * `parentSession` comes from the immutable SessionHeader; the parent's title is
 * a display-only hint folded from its authoritative Session Log.
 *
 * Every stage is best effort: a live-snapshot or title-read failure returns the
 * bare parent id and never blocks binding the child. Title sources, cheapest
 * first:
 * 1. the parent is LIVE in this process — fold its in-memory events (no I/O);
 * 2. the host's lightweight `sessionQuery.readTitle` — folds only the title
 *    event instead of decompressing and cloning the complete parent log. A
 *    successful read with no title ends the search;
 * 3. `readSession` — only when the host has no `readTitle` capability.
 */
export declare function resolveSessionLineage(ctx: Context, parentSession: string | undefined): Promise<{
    parentSession: string;
    parentTitle?: string;
} | undefined>;
/**
 * the `session_reset` control event. Emitted BEFORE the child's initial
 * events when `tuiAlreadyStarted=true` (in-process fork/rewind rebind). Rust
 * clears ALL session-derived state (presentation nodes, live viewport, tools,
 * approval/question, shell handshake, pickers, status snapshot, watermark)
 * while preserving process/UI preferences (screen mode, display/status config,
 * visibility, command registry, multiline, image limits). Replay rebuilds
 * the input history from the target session's log.
 *
 * The new session's initial events ride the SAME `pushEvents` batch after this
 * control (ingress drains control tier first), so the presentation model is
 * rebuilt from the child's prefix in one drain cycle.
 *
 * Payload: `{ sessionId: string, generation?: number, sessionSwitch?: true,
 * draftPrefill?: string }` — presentation identity only.
 * `sessionSwitch: true` marks the resume-existing switch: Rust swaps
 * the composer draft with its per-session stash (auto-stash at resume-apply,
 * restored on switch-back). Fork/rewind rebinds omit the flag — the draft
 * deliberately survives them. `draftPrefill` rides the fork
 * rebind: Rust writes it into the composer as a real, editable, UNSENT draft
 * from `/fork <directive>` only if the draft is empty.
 */
export declare function bootstrapSeedSelection(defaultModel: {
    currentSelection(): {
        provider: string;
        model: string;
        reasoningEffort?: string;
    };
} | undefined, config: {
    provider?: string;
    model?: string;
}): ModelSelection;
/** The data service writes the seed once. The caller owns it until createFromData,
 * which closes it on failure or when the returned handle is disposed. */
export declare function prepareAgentFork(ctx: Context, config: PluginConfig, source: Session, at: SessionSeq, origin?: 'side'): Promise<PendingFork<AgentHandle>>;
export declare function attachForkWorkspace(ctx: Context, source: Session, child: Session): Promise<void>;
export declare function createOrResumeAgent(ctx: Context, config: PluginConfig, logger: Logger, resumeSessionId: string | undefined, strictResume?: boolean): Promise<AgentHandle>;
/**
 * the `chat_start` control payload carries the session cwd as an
 * optional presentation string (never a Cordis Context or DSH
 * service object) and, when the attachment store is composed, its runtime
 * image limits (`imageLimits` — presentation numbers only; the official DSH
 * admission at submit time stays the authoritative gate). The Rust side uses
 * the cwd as the base for local `!` path completion and the limits as the
 * composer image preflight; absent values degrade to the Rust process cwd /
 * the store defaults. Both chat entry paths (picker `pick` → enterChat and
 * direct resume) emit it.
 *
 * the payload also carries the fork lineage —
 * `parentSession` (immutable header id) and `parentTitle` (folded from the
 * parent's Session Log when resolvable) — so the TUI can show a dim
 * 「从 <title> 分支」 header marker. A root session carries neither.
 */
export declare function chatStartEvent(agentId: string, cwd: string | undefined, imageLimits?: ImageLimitsPayload, lineage?: {
    parentSession: string;
    parentTitle?: string;
}, startupScreenMode?: 'fullscreen' | 'minimal', title?: string, branchSource?: {
    id: string;
    title?: string;
}, replayThroughSeq?: number, generation?: number): PresentationEvent & {
    payload: Record<string, JsonValue>;
};
/**
 * 启动模式 → `chat_start.startupScreenMode` 折算。
 * `fullscreen`/`minimal` 原样携带；`remember` 取本进程最后一次显式切换，
 * 无记录 = 省略字段（Rust 保持 fullscreen 出厂默认）。
 */
export declare function sessionResetEvent(sessionId: string, generation?: number, options?: {
    sessionSwitch?: boolean;
    draftPrefill?: string;
    awaitResumeCommit?: boolean;
}): PresentationEvent;
export { archivedSessionIdsOf, pinnedSessionIdsOf, pinnedSessionIdOrderOf, recordSessionOpened, recordSessionSeen, applySessionListBadges, perSessionLiveStatus, liveSessionsStatusOf, } from './session-badges.js';
export { liveResumeSnapshot, resumePickerLifeRegistered, releaseResumeSnapshot, buildResumePickerControlEvent, ensureResumePickerWatch, stopResumePickerWatch, buildResumePickerRefreshEvent, noteResumePickerActivity, buildResumePickerLightEvent, pushResumeSearchResults, runResumeSearch, requestResumePickerLoadAll, resumeGuardHint, } from './resume-picker-runtime.js';
export type { ResumeNotice, ResumePickerSnapshot, } from './resume-picker-runtime.js';
export { currentSessionCwdOf } from './state.js';
export { pushControlNew, inputLockSeq } from './window-control.js';
