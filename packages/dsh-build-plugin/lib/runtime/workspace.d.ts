import type { Context } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import type { EnvironmentId } from '@deepseek-ai/dsh-workspace';
import { type RuntimeState } from './state.js';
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
    private read;
    /** Enumerate identities, but inspect the filesystem for the selected one only. */
    listWorkspaces(selectedId?: string): Promise<WorkspaceReview>;
    /** Called inside the input-locked new-session transition, before enterChat. */
    createIn(workspaceId: string): Promise<AgentHandle>;
    saveResources(workspaceId: string, before: WorkspaceSnapshot, next: readonly WorkspaceDirectory[]): Promise<SaveResult>;
}
export {};
