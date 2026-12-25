/** The exact registry the host uses for this agent, preset first. */
export function resolveSkillRegistry(ctx, agent) {
    return ctx.agentPresets?.serviceFor(agent, 'skills') ?? ctx.skills;
}
/** Native cwd lookup contract: `workingDirectory.ensure(agent, signal)`. */
export async function resolveSkillCwd(ctx, agent, signal) {
    const workingDirectory = ctx.workingDirectory;
    if (workingDirectory === undefined) {
        throw new Error('workingDirectory service is unavailable');
    }
    return workingDirectory.ensure(agent, signal);
}
/** Only user-invocable skills belong to the human-facing completion catalog. */
export function isUserInvocableSkill(skill) {
    return skill.invocation?.userInvocable === true;
}
/** Map one successful catalog observation to the Rust presentation rows. */
export function skillCatalogDto(skills) {
    const out = [];
    const seen = new Set();
    for (const skill of skills) {
        if (!isUserInvocableSkill(skill) || seen.has(skill.name))
            continue;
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
export async function resolveUserInvocableSkill(ctx, agent, name, signal) {
    const registry = resolveSkillRegistry(ctx, agent);
    if (registry === undefined) {
        throw new Error('skill registry is unavailable (neither the Agent preset nor the host composition mounts it)');
    }
    const cwd = await resolveSkillCwd(ctx, agent, signal);
    const skill = await registry.get(name, { cwd, scope: agent, signal });
    if (skill === undefined || !isUserInvocableSkill(skill))
        return undefined;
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
    pushControl;
    warn;
    version = 0;
    generation = 0;
    requestSeq = 0;
    controller = null;
    ctx = null;
    agent = null;
    identity = null;
    lastGood = [];
    active = false;
    disposeChange = null;
    constructor(pushControl, warn = () => { }) {
        this.pushControl = pushControl;
        this.warn = warn;
    }
    /** Install for one exact Agent; returns the disposer. */
    install(ctx, agent) {
        this.dispose();
        this.ctx = ctx;
        this.agent = agent;
        this.active = true;
        this.identity = null;
        this.lastGood = [];
        const generation = ++this.generation;
        this.pushCatalog([]);
        this.disposeChange = ctx.on('skills/change', () => {
            if (this.active && this.generation === generation)
                void this.refresh();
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
    invalidateIdentity() {
        if (!this.active)
            return;
        this.identity = null;
        this.lastGood = [];
        this.abort();
        this.pushCatalog([]);
        void this.refresh();
    }
    /** Refresh at a liveness boundary (direct-start post-ready replay). */
    refresh() {
        if (!this.active || this.ctx === null || this.agent === null)
            return;
        const generation = this.generation;
        const ctx = this.ctx;
        const agent = this.agent;
        const seq = ++this.requestSeq;
        this.abort();
        const controller = new AbortController();
        this.controller = controller;
        void (async () => {
            const stale = () => !this.active ||
                this.generation !== generation ||
                this.requestSeq !== seq ||
                controller.signal.aborted;
            let cwd;
            let preset;
            try {
                cwd = await resolveSkillCwd(ctx, agent, controller.signal);
                preset = ctx.agentPresets?.composedPreset(agent.ctx);
            }
            catch (error) {
                if (stale())
                    return;
                // No identity was established (install / just invalidated): rows are
                // already empty. An established same-identity refresh failure keeps the
                // last good catalog; it must never list without a resolved cwd.
                this.warn(`[dsh-build-tui] skill catalog cwd unavailable: ${error instanceof Error ? error.message : String(error)}`);
                return;
            }
            if (stale())
                return;
            const identity = `${preset ?? ''}\u0000${cwd}`;
            if (this.identity !== identity) {
                this.identity = identity;
                this.lastGood = [];
                this.pushCatalog([]);
            }
            const registry = resolveSkillRegistry(ctx, agent);
            if (registry === undefined) {
                this.warn('[dsh-build-tui] skill registry unavailable: neither the agent preset nor the host composition mounts @deepseek-ai/dsh-skill');
                return;
            }
            try {
                const listed = await registry.list({ cwd, scope: agent, signal: controller.signal });
                if (stale())
                    return;
                this.lastGood = skillCatalogDto(listed);
                this.pushCatalog(this.lastGood);
            }
            catch (error) {
                if (stale())
                    return;
                // Same identity: keep the last good rows. A changed identity already
                // cleared them above, so an old-cwd catalog can never survive.
                this.warn(`[dsh-build-tui] skill catalog refresh failed: ${error instanceof Error ? error.message : String(error)}`);
            }
        })();
    }
    pushCatalog(skills) {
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
    abort() {
        this.controller?.abort();
        this.controller = null;
    }
    dispose() {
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
//# sourceMappingURL=skills.js.map