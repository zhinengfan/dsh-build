/**
 * dsh-build — native skill catalog bridge for.
 *
 * The host owns skills: discovery, invocation policy and body loading all live
 * behind the public `ctx.skills` service. This module only adapts that public
 * seam into one presentation DTO for the Rust composer:
 *
 *   { kind: 'skills', payload: { version, skills: [{ name, description }] } }
 *
 * and exposes the same scoped, cwd-sensitive lookup for the host-side submit
 * resolution. It never registers skills as commands and never parses a user
 * message into an invocation — the installed host's own `agent/pre-step`
 * recognizes `/skill-name` and injects the loaded instructions.
 *
 * Scope is preset-first, matching the installed official consumer
 * (`dsh-api-session-controller`):
 *
 *   presets?.serviceFor(agent, 'skills') ?? ctx.get('skills')
 *
 * `ctx.get('skills')` alone can select the host registry while the agent's
 * preset composition mounted a different (scoped) one.
 */
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { PresentationEvent } from './types.js';
/** The public skill summary fields this adapter consumes. */
export interface SkillSummaryLike {
    readonly name: string;
    readonly description: string;
    readonly invocation?: {
        readonly userInvocable?: boolean;
    } | undefined;
}
/** A loaded skill definition (the adapter only reads the summary fields). */
export type SkillDefinitionLike = SkillSummaryLike;
export interface SkillListOptionsLike {
    readonly cwd: string;
    readonly scope?: unknown;
    readonly signal?: AbortSignal;
}
/** The public `ctx.skills` registry face (duck-typed, no new dependency). */
export interface SkillRegistryLike {
    list(options: SkillListOptionsLike): Promise<readonly SkillSummaryLike[]>;
    get(name: string, options: SkillListOptionsLike): Promise<SkillDefinitionLike | undefined>;
}
/** The public `ctx.agentPresets` face used for preset-scoped resolution. */
export interface AgentPresetsLike {
    serviceFor(agent: Agent, name: 'skills'): SkillRegistryLike | undefined;
    composedPreset(ctx: unknown): string | undefined;
}
/** The public `ctx.workingDirectory.ensure` face. */
export interface WorkingDirectoryLike {
    ensure(agent: Agent, signal?: AbortSignal): Promise<string>;
}
/** Same-process services consumed by the catalog and submit lookup. */
export interface SkillSeamContext {
    readonly skills?: SkillRegistryLike | undefined;
    readonly agentPresets?: AgentPresetsLike | undefined;
    readonly workingDirectory?: WorkingDirectoryLike | undefined;
    on(name: string, listener: () => void): () => boolean;
}
/** Presentation-safe skill row. */
export interface SkillSummaryDto {
    name: string;
    description: string;
}
/** The exact registry the host uses for this agent, preset first. */
export declare function resolveSkillRegistry(ctx: SkillSeamContext, agent: Agent): SkillRegistryLike | undefined;
/** Native cwd lookup contract: `workingDirectory.ensure(agent, signal)`. */
export declare function resolveSkillCwd(ctx: SkillSeamContext, agent: Agent, signal: AbortSignal): Promise<string>;
/** Only user-invocable skills belong to the human-facing completion catalog. */
export declare function isUserInvocableSkill(skill: SkillSummaryLike): boolean;
/** Map one successful catalog observation to the Rust presentation rows. */
export declare function skillCatalogDto(skills: readonly SkillSummaryLike[]): SkillSummaryDto[];
/**
 * Resolve ONE current user-invocable skill for the host submit path.
 *
 * Preset-scoped registry and `workingDirectory.ensure` are both part of the
 * native lookup contract. Any failure propagates to the caller, which must treat
 * it as "not resolved" (the existing unknown-command path) rather than sending
 * a message that merely looks like a skill invocation.
 */
export declare function resolveUserInvocableSkill(ctx: SkillSeamContext, agent: Agent, name: string, signal: AbortSignal): Promise<SkillSummaryDto | undefined>;
/**
 * Per-agent catalog push bridge.
 *
 * Identity = effective cwd + preset id. A changed identity clears the visible
 * rows and invalidates any in-flight observation; a same-identity refresh
 * failure may keep the last good catalog. `install` always starts from an empty
 * catalog so an agent switch or cwd invalidation can never display rows from a
 * previous identity.
 */
export declare class SkillCatalogBridge {
    private readonly pushControl;
    private readonly warn;
    private version;
    private generation;
    private requestSeq;
    private controller;
    private ctx;
    private agent;
    private identity;
    private lastGood;
    private active;
    private disposeChange;
    constructor(pushControl: (event: PresentationEvent) => void, warn?: (message: string) => void);
    /** Install for one exact Agent; returns the disposer. */
    install(ctx: SkillSeamContext, agent: Agent): () => void;
    /**
     * A working-directory transition is an identity change even for the same
     * Agent: clear immediately and reject any in-flight old-cwd observation.
     */
    invalidateIdentity(): void;
    /** Refresh at a liveness boundary (direct-start post-ready replay). */
    refresh(): void;
    private pushCatalog;
    private abort;
    private dispose;
}
