import { watchUserSettings } from '../config/user-settings.js';
/** The preset owns present. An Agent restriction covers both native and PTC calls. */
export function bindPresentSetting(ctx, config) {
    const restrictions = new Map();
    const release = (agent) => {
        const lift = restrictions.get(agent);
        restrictions.delete(agent);
        lift?.();
    };
    const sync = (agent) => {
        if (config.presentEnabled?.get() !== false)
            release(agent);
        else if (!restrictions.has(agent)) {
            restrictions.set(agent, agent.ctx.tools.restrict({ deny: ['present'] }));
        }
    };
    const syncAll = () => {
        for (const agent of ctx.agents.list())
            sync(agent);
    };
    ctx.on('agent/created', ({ agent }) => { sync(agent); return undefined; });
    ctx.on('agent/disposed', ({ agent }) => { release(agent); });
    watchUserSettings(ctx, syncAll);
    ctx.effect(() => () => {
        for (const agent of restrictions.keys())
            release(agent);
    }, 'dsh-build: present restrictions');
    syncAll();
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