import type { Context } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import { SessionId } from '@deepseek-ai/dsh-session';
import type { EnvironmentId } from '@deepseek-ai/dsh-workspace';
import type { RuntimeState } from './state.js';
/** An absent membership is meaningful only after a successful lookup. */
export declare function directWorkspace(ctx: Context, id: SessionId): import("@deepseek-ai/dsh-workspace").Workspace | undefined;
export declare function sessionWasStored(ctx: Context, id: SessionId): Promise<boolean>;
/** A failed attach can still have committed. Report only what a fresh
 * lookup confirms and never undo a host write on the user's behalf. */
export declare class SessionCreationError extends Error {
    constructor(ctx: Context, id: SessionId, cause: unknown);
}
export interface SessionLocation {
    sessionId: string;
    binding: 'bound' | 'unbound' | 'unknown';
    workspaceId?: string;
    workspaceName?: string;
    mainDirectory?: string;
    startDirectory?: string;
    workingDirectory?: string;
}
export interface WorkspaceDirectory {
    path: string;
    physical?: string;
    state: 'available' | 'unavailable';
}
interface WorkspaceRecord {
    id: string;
    name: string;
    environmentId?: EnvironmentId;
    revision?: string;
    directories: WorkspaceDirectory[];
    affectedSessionIds: string[];
    unavailableReason?: 'registry' | 'empty' | 'environment' | 'readonly' | 'pending';
}
export interface WorkspaceSnapshot extends WorkspaceRecord {
    /** The session being inspected may belong to a different workspace. */
    session: SessionLocation;
    processes: string[];
    terminalsUnknown: boolean;
    readOnly: boolean;
}
export type WorkspaceReview = {
    choices: {
        id: string;
        name: string;
    }[];
    actual: WorkspaceSnapshot;
};
type DirectoryIssue = 'emptyList' | 'absolute' | 'missing' | 'duplicate' | 'changed';
type SaveStatus = DirectoryIssue | 'conflict' | 'unavailable' | 'failed' | 'unknown' | 'saved' | 'verified';
type SaveResult = {
    status: SaveStatus;
    review: WorkspaceReview;
};
/** Only new paths are canonicalized for storage. An unavailable stored
 * directory may stay where it is but cannot be promoted to main. */
export declare function checkDirectories(before: WorkspaceSnapshot, paths: readonly string[]): Promise<{
    directories: WorkspaceDirectory[];
    issue?: DirectoryIssue;
}>;
export declare class WorkspaceHost {
    private readonly ctx;
    private readonly state;
    private readonly options;
    constructor(ctx: Context, state: RuntimeState, options?: {
        create?: (cwd: string) => Promise<AgentHandle>;
        current?: () => boolean;
        timeoutMs?: number;
        sessionId?: string;
    });
    /** Resolve only direct membership. Cold locations are read on demand,
     * without opening a writable session or scanning every picker row. */
    describeSession(id: string, start?: string, signal?: AbortSignal): Promise<SessionLocation>;
    private inspectSession;
    private read;
    /** Enumerate identities, but inspect the filesystem for the selected one only. */
    listWorkspaces(selectedId?: string): Promise<WorkspaceReview>;
    /** A requested workspace chooses the startup directory. Never infer an ID from a path. */
    mainDirectory(id: string): string;
    /** Called before enterChat, with the composer still locked or not yet mounted. */
    createIn(workspaceId: string): Promise<AgentHandle>;
    saveResources(workspaceId: string, before: WorkspaceSnapshot, next: readonly WorkspaceDirectory[]): Promise<SaveResult>;
}
export {};
