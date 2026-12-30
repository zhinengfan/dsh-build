import type { Context } from '@deepseek-ai/cordis';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import { SessionId, type Session, type SessionEvent, type SessionSeq } from '@deepseek-ai/dsh-session';
import type { WorkspaceId } from '@deepseek-ai/dsh-workspace';
import type { PluginConfig } from '../types.js';
/** RC2 treats an in-process caller as the owner. A remote call retains its
 * actual principal. A hint has no arguments, a concrete fork names its cut. */
export declare function canFork(ctx: Context, sessionId: SessionId, atSeq?: number): boolean;
export declare function sideBoundary(events: readonly SessionEvent[], through?: number): SessionSeq | undefined;
export type ForkKind = 'timeline' | 'fork' | 'rewind' | 'side';
export declare class ForkRefused extends Error {
}
export interface ForkTarget {
    id: SessionId;
    workspaceId?: WorkspaceId;
}
/** The caller flushes the source first. Ownership transfers exactly once,
 * at createFromData, including when the host rejects the handoff. */
export declare function createAgentFork(ctx: Context, config: PluginConfig, source: Session, at: SessionSeq, kind: ForkKind, current: () => boolean, stored: (target: ForkTarget) => void): Promise<AgentHandle>;
export declare function attachForkWorkspace(ctx: Context, parent: Session, target: ForkTarget, current: () => boolean): Promise<void>;
