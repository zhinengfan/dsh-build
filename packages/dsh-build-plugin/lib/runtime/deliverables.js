import { AgentToolRegistry } from '@deepseek-ai/dsh-tools/pipeline';
import { apply as mountPresent } from '@deepseek-ai/dsh-tool-present';
/**
 * Keep the Host's executor and its result listener alive for admitted calls.
 * The live setting changes the next step's tool set.
 */
export function installDeliverables(ctx, enabled) {
    if (ctx.tools.get('present') !== undefined)
        return;
    const registry = new AgentToolRegistry();
    mountPresent(ctx.extend({
        tools: registry,
        fs: ctx.get('fs'),
        workingDirectory: ctx.get('workingDirectory'),
    }), { maxFiles: 8 });
    ctx.tools.include(registry);
    const presets = ctx.get('agentPresets');
    const refresh = (agent) => {
        const preset = presets?.presetForSession(agent.session) ?? presets?.composedPreset(agent.ctx);
        const visible = enabled(String(agent.session.id)) && (preset == null || ['standard', 'ptc', 'cordis'].includes(preset));
        registry.set(agent, visible ? ['present'] : []);
    };
    ctx.on('agent/created', ({ agent }) => { refresh(agent); });
    ctx.on('agent-preset/selected', (id) => {
        const agent = ctx.agents.get(id);
        if (agent !== undefined)
            refresh(agent);
    });
    for (const agent of ctx.agents.list())
        refresh(agent);
    return refresh;
}
/** One visible file per path in the finished turn, using its latest declaration. */
export function presentedFiles(events, turn) {
    const files = new Map();
    for (const event of events) {
        if (event.type !== 'deliverables/presented')
            continue;
        const data = event.data;
        if (data?.turn !== turn || !Array.isArray(data.files))
            continue;
        for (const raw of data.files) {
            if (typeof raw !== 'object' || raw === null)
                continue;
            const { path, description } = raw;
            if (typeof path !== 'string' || path.length === 0)
                continue;
            files.set(path, typeof description === 'string' ? { path, description } : { path });
        }
    }
    return [...files.values()];
}
//# sourceMappingURL=deliverables.js.map