import type { Context } from '@deepseek-ai/cordis';
import { AgentToolRegistry } from '@deepseek-ai/dsh-tools/pipeline';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { SessionEvent } from '@deepseek-ai/dsh-session';
import { apply as mountPresent } from '@deepseek-ai/dsh-tool-present';

type PresentedFile = { path: string; description?: string };

/**
 * Keep the Host's executor and its result listener alive for admitted calls.
 * The live setting changes the next step's tool set.
 */
export function installDeliverables(ctx: Context, enabled: (sessionId: string) => boolean): ((agent: Agent) => void) | undefined {
  if (ctx.tools.get('present') !== undefined) return;
  const registry = new AgentToolRegistry();
  mountPresent(ctx.extend({
    tools: registry,
    fs: ctx.get('fs'),
    workingDirectory: ctx.get('workingDirectory'),
  }), { maxFiles: 8 });
  ctx.tools.include(registry);
  const presets = ctx.get('agentPresets');
  const refresh = (agent: Agent): void => {
    const preset = presets?.presetForSession(agent.session) ?? presets?.composedPreset(agent.ctx);
    const visible = enabled(String(agent.session.id)) && (preset == null || ['standard', 'ptc', 'cordis'].includes(preset));
    registry.set(agent, visible ? ['present'] : []);
  };
  ctx.on('agent/created', ({ agent }): undefined => { refresh(agent); });
  ctx.on('agent-preset/selected', (id) => {
    const agent = ctx.agents.get(id);
    if (agent !== undefined) refresh(agent);
  });
  for (const agent of ctx.agents.list()) refresh(agent);
  return refresh;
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
