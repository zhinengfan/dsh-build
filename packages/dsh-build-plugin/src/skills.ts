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
  readonly invocation?: { readonly userInvocable?: boolean } | undefined;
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
export function resolveSkillRegistry(
  ctx: SkillSeamContext,
  agent: Agent,
): SkillRegistryLike | undefined {
  return ctx.agentPresets?.serviceFor(agent, 'skills') ?? ctx.skills;
}

/** Native cwd lookup contract: `workingDirectory.ensure(agent, signal)`. */
export async function resolveSkillCwd(
  ctx: SkillSeamContext,
  agent: Agent,
  signal: AbortSignal,
): Promise<string> {
  const workingDirectory = ctx.workingDirectory;
  if (workingDirectory === undefined) {
    throw new Error('workingDirectory service is unavailable');
  }
  return workingDirectory.ensure(agent, signal);
}

/** Only user-invocable skills belong to the human-facing completion catalog. */
export function isUserInvocableSkill(skill: SkillSummaryLike): boolean {
  return skill.invocation?.userInvocable === true;
}

/** Map one successful catalog observation to the Rust presentation rows. */
export function skillCatalogDto(
  skills: readonly SkillSummaryLike[],
): SkillSummaryDto[] {
  const out: SkillSummaryDto[] = [];
  const seen = new Set<string>();
  for (const skill of skills) {
    if (!isUserInvocableSkill(skill) || seen.has(skill.name)) continue;
    seen.add(skill.name);
    out.push({ name: skill.name, description: skill.description });
  }
  return out;
}

/**
 * Resolve ONE current user-invocable skill for the host submit path.
 *
 * Preset-scoped registry and `workingDirectory.ensure` are both part of the
 * native lookup contract. Any failure propagates to the caller, which must treat
 * it as "not resolved" (the existing unknown-command path) rather than sending
 * a message that merely looks like a skill invocation.
 */
export async function resolveUserInvocableSkill(
  ctx: SkillSeamContext,
  agent: Agent,
  name: string,
  signal: AbortSignal,
): Promise<SkillSummaryDto | undefined> {
  const registry = resolveSkillRegistry(ctx, agent);
  if (registry === undefined) {
    throw new Error('skill registry is unavailable (neither the Agent preset nor the host composition mounts it)');
  }
  const cwd = await resolveSkillCwd(ctx, agent, signal);
  const skill = await registry.get(name, { cwd, scope: agent, signal });
  if (skill === undefined || !isUserInvocableSkill(skill)) return undefined;
  return { name: skill.name, description: skill.description };
}

/**
 * Per-agent catalog push bridge.
 *
 * Identity = effective cwd + preset id. A changed identity clears the visible
 * rows and invalidates any in-flight observation; a same-identity refresh
 * failure may keep the last good catalog. `install` always starts from an empty
 * catalog so an agent switch or cwd invalidation can never display rows from a
 * previous identity.
 */
export class SkillCatalogBridge {
  private version = 0;
  private generation = 0;
  private requestSeq = 0;
  private controller: AbortController | null = null;
  private ctx: SkillSeamContext | null = null;
  private agent: Agent | null = null;
  private identity: string | null = null;
  private lastGood: SkillSummaryDto[] = [];
  private active = false;
  private disposeChange: (() => boolean) | null = null;

  constructor(
    private readonly pushControl: (event: PresentationEvent) => void,
    private readonly warn: (message: string) => void = () => {},
  ) {}

  /** Install for one exact Agent; returns the disposer. */
  install(ctx: SkillSeamContext, agent: Agent): () => void {
    this.dispose();
    this.ctx = ctx;
    this.agent = agent;
    this.active = true;
    this.identity = null;
    this.lastGood = [];
    const generation = ++this.generation;
    this.pushCatalog([]);
    this.disposeChange = ctx.on('skills/change', () => {
      if (this.active && this.generation === generation) void this.refresh();
    });
    void this.refresh();
    return () => {
      if (this.generation === generation) {
        this.generation += 1;
        this.abort();
        this.active = false;
        this.ctx = null;
        this.agent = null;
        this.identity = null;
        this.lastGood = [];
        this.disposeChange?.();
        this.disposeChange = null;
      }
    };
  }

  /**
   * A working-directory transition is an identity change even for the same
   * Agent: clear immediately and reject any in-flight old-cwd observation.
   */
  invalidateIdentity(): void {
    if (!this.active) return;
    this.identity = null;
    this.lastGood = [];
    this.abort();
    this.pushCatalog([]);
    void this.refresh();
  }

  /** Refresh at a liveness boundary (direct-start post-ready replay). */
  refresh(): void {
    if (!this.active || this.ctx === null || this.agent === null) return;
    const generation = this.generation;
    const ctx = this.ctx;
    const agent = this.agent;
    const seq = ++this.requestSeq;
    this.abort();
    const controller = new AbortController();
    this.controller = controller;
    void (async () => {
      const stale = (): boolean =>
        !this.active ||
        this.generation !== generation ||
        this.requestSeq !== seq ||
        controller.signal.aborted;
      let cwd: string;
      let preset: string | undefined;
      try {
        cwd = await resolveSkillCwd(ctx, agent, controller.signal);
        preset = ctx.agentPresets?.composedPreset(agent.ctx);
      } catch (error) {
        if (stale()) return;
        // No identity was established (install / just invalidated): rows are
        // already empty. An established same-identity refresh failure keeps the
        // last good catalog; it must never list without a resolved cwd.
        this.warn(
          `[dsh-build-tui] skill catalog cwd unavailable: ${error instanceof Error ? error.message : String(error)}`,
        );
        return;
      }
      if (stale()) return;
      const identity = `${preset ?? ''}\u0000${cwd}`;
      if (this.identity !== identity) {
        this.identity = identity;
        this.lastGood = [];
        this.pushCatalog([]);
      }
      const registry = resolveSkillRegistry(ctx, agent);
      if (registry === undefined) {
        this.warn(
          '[dsh-build-tui] skill registry unavailable: neither the agent preset nor the host composition mounts @deepseek-ai/dsh-skill',
        );
        return;
      }
      try {
        const listed = await registry.list({ cwd, scope: agent, signal: controller.signal });
        if (stale()) return;
        this.lastGood = skillCatalogDto(listed);
        this.pushCatalog(this.lastGood);
      } catch (error) {
        if (stale()) return;
        // Same identity: keep the last good rows. A changed identity already
        // cleared them above, so an old-cwd catalog can never survive.
        this.warn(
          `[dsh-build-tui] skill catalog refresh failed: ${error instanceof Error ? error.message : String(error)}`,
        );
      }
    })();
  }

  private pushCatalog(skills: readonly SkillSummaryDto[]): void {
    this.version += 1;
    this.pushControl({
      seq: 0xffffffff,
      kind: 'skills',
      payload: {
        version: this.version,
        skills: skills.map((skill) => ({ name: skill.name, description: skill.description })),
      },
      control: true,
    });
  }

  private abort(): void {
    this.controller?.abort();
    this.controller = null;
  }

  private dispose(): void {
    if (this.active || this.disposeChange !== null) {
      this.generation += 1;
      this.abort();
      this.active = false;
      this.ctx = null;
      this.agent = null;
      this.identity = null;
      this.lastGood = [];
      this.disposeChange?.();
      this.disposeChange = null;
    }
  }
}
