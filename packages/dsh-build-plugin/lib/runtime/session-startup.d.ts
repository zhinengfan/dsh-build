import type { Context, Logger } from '@deepseek-ai/cordis';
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
export declare function gatherClaimCandidates(ctx: Context, state: RuntimeState, cwd: string, signal?: AbortSignal, workspaceId?: string): Promise<{
    workspace: import("@deepseek-ai/dsh-workspace/types").WorkspaceId | undefined;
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
export declare function agentSetup(ctx: Context, mode: 'new' | 'resume'): {
    id: string | undefined;
    setup: (agentCtx: Context, agent: import("@deepseek-ai/dsh-agent").Agent) => Promise<void | import("@deepseek-ai/dsh-agent").AgentSetupCommit>;
};
export declare function createOrResumeAgent(ctx: Context, config: PluginConfig, logger: Logger, resumeSessionId: string | undefined, cwd?: string): Promise<AgentHandle>;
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
}, replayThroughSeq?: number, generation?: number, instance?: string, forkAllowed?: boolean): PresentationEvent & {
    payload: Record<string, JsonValue>;
};
/** A session switch restores the target's own draft. A fork directive is
 * an editable, unsent prefill delivered with the child's replay only. */
export declare function sessionResetEvent(sessionId: string, generation?: number, options?: {
    sessionSwitch?: boolean;
    draftPrefill?: string;
    awaitResumeCommit?: boolean;
    instance?: string;
    liveInstances?: string[];
}): PresentationEvent;
export { archivedSessionIdsOf, pinnedSessionIdsOf, pinnedSessionIdOrderOf, recordSessionOpened, recordSessionSeen, applySessionListBadges, perSessionLiveStatus, liveSessionsStatusOf, } from './session-badges.js';
export { liveResumeSnapshot, releaseResumeSnapshot, buildResumePickerControlEvent, ensureResumePickerWatch, stopResumePickerWatch, buildResumePickerRefreshEvent, noteResumePickerActivity, buildResumePickerLightEvent, requestResumePickerLoadAll, resumeGuardHint, } from './resume-picker-runtime.js';
export type { ResumeNotice, ResumePickerSnapshot, } from './resume-picker-runtime.js';
export { currentSessionCwdOf } from './state.js';
export { pushControlNew, inputLockSeq } from './window-control.js';
