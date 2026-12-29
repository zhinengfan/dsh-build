import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { SessionEvent } from '@deepseek-ai/dsh-session';
import { watchUserSettings } from '../config/user-settings.js';
import type { PluginConfig } from '../types.js';

type PresentedFile = { path: string; description?: string };

/** The preset owns present. An Agent restriction covers both native and PTC calls. */
export function bindPresentSetting(ctx: Context, config: PluginConfig): void {
  const restrictions = new Map<Agent, () => void>();
  const release = (agent: Agent) => {
    const lift = restrictions.get(agent);
    restrictions.delete(agent);
    lift?.();
  };
  const sync = (agent: Agent) => {
    if (config.presentEnabled?.get() !== false) release(agent);
    else if (!restrictions.has(agent)) {
      restrictions.set(agent, agent.ctx.tools.restrict({ deny: ['present'] }));
    }
  };
  const syncAll = () => {
    for (const agent of ctx.agents.list()) sync(agent);
  };
  ctx.on('agent/created', ({ agent }) => { sync(agent); return undefined; });
  ctx.on('agent/disposed', ({ agent }) => { release(agent); });
  watchUserSettings(ctx, syncAll);
  ctx.effect(() => () => {
    for (const agent of restrictions.keys()) release(agent);
  }, 'dsh-build: present restrictions');
  syncAll();
}

/** One visible file per path in the finished turn, using its latest declaration. */
export function presentedFiles(events: readonly SessionEvent[], turn: number): PresentedFile[] {
  const files = new Map<string, PresentedFile>();
  for (const event of events) {
    if ((event.type as string) !== 'deliverables/presented') continue;
    const data = event.data as unknown as { turn: number; files?: unknown };
    if (data?.turn !== turn || !Array.isArray(data.files)) continue;
    for (const raw of data.files as unknown[]) {
      if (typeof raw !== 'object' || raw === null) continue;
      const { path, description } = raw as { path?: unknown; description?: unknown };
      if (typeof path !== 'string' || path.length === 0) continue;
      files.set(path, typeof description === 'string' ? { path, description } : { path });
    }
  }
  return [...files.values()];
}
