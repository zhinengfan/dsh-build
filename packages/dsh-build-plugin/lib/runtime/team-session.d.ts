import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { type Session } from '@deepseek-ai/dsh-session';
import { type SubagentRunInfo, type SubagentRunEndInfo, type SubagentResult } from '@deepseek-ai/dsh-subagent';
import type { SessionObservationLike } from './work-surfaces.js';
export type SubagentSurfaceEntry = {
    readonly kind: 'child';
    readonly id: string;
    readonly activity: 'running' | 'inactive';
    readonly hasChildren: boolean;
    readonly mode: 'one-shot' | 'continuable' | 'external';
    readonly label?: string;
    readonly name?: string;
    readonly parentId: string;
    readonly depth: number;
} | {
    readonly kind: 'diagnostic';
    readonly id: string;
    readonly reason: 'corrupt' | 'unsupported' | 'unavailable';
    readonly parentId: string;
    readonly depth: number;
};
export declare function teamRoster(root: string, rows: readonly SubagentSurfaceEntry[]): {
    entries: Map<string, SubagentSurfaceEntry>;
    counts: {
        members: number;
        oneShot: number;
        external: number;
    };
};
/** Never mistake a fork-inherited ancestor descriptor for the selected child. */
export declare function memberDescriptor(cut: SessionObservationLike, parentId: string): import("@deepseek-ai/dsh-subagent").SubagentDescriptorData | undefined;
export type MemberEdge = SubagentRunInfo | SubagentRunEndInfo;
export declare function subscribeMemberRuns(ctx: Context, onEdge: (edge: MemberEdge) => void): () => void;
type MemberRun = {
    runId: string;
    parentId: string;
    residency?: 'resident' | 'exited';
    provider: string;
    result?: ReturnType<typeof memberResult>;
};
declare function memberResult(result: Pick<SubagentResult, 'stopReason' | 'output'>): {
    text?: string | undefined;
    stopReason: import("@deepseek-ai/dsh-subagent").SubagentStopReason;
    hasOutput: boolean;
};
export declare class MemberRuns {
    private readonly runs;
    private readonly retired;
    get(id: string): MemberRun | undefined;
    record(edge: MemberEdge): boolean;
}
export interface TeamTask {
    readonly id: string;
    readonly subject: string;
    readonly description: string;
    readonly status: string;
    readonly ready: boolean;
    readonly blockedBy: readonly string[];
    readonly ownerId?: string;
    readonly ownerName?: string;
    readonly writeScopeWarnings: readonly string[];
}
/** The Team service provided by the standard composition. */
export interface TeamSurface {
    setEnabled(root: Agent, enabled: boolean, signal?: AbortSignal): Promise<void>;
}
export interface TeamProjection {
    readonly enabled: boolean;
    readonly tasks: readonly TeamTask[];
    readonly failure?: string;
}
/** The view query is valid even when Team mode is disabled. */
export declare function readTeamProjection(agent: Agent): TeamProjection | undefined;
export declare function explicitResume(args: readonly string[], profile?: string): string | undefined;
/** Verify the durable address before asking the ordinary Agent registry to resume it. */
export declare function verifyExplicitResume(ctx: Context, target: string): Promise<void>;
export declare function renameSession(ctx: Context, session: Session, title: string): Promise<string>;
export {};
