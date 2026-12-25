import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { type Session } from '@deepseek-ai/dsh-session';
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
