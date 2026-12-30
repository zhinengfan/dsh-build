import { resolve } from 'node:path';
import { createRequire } from 'node:module';
import { Context } from '@deepseek-ai/cordis';
import SessionStore from '@deepseek-ai/dsh-session-store';
import PersistedSessionDataService from '@deepseek-ai/dsh-session-data-persisted';
import SessionProjectionRegistry from '@deepseek-ai/dsh-session-projection';

/** Use the pinned host's registered inbox rather than implementing its fold in tests. */
export async function agentLoopContext() {
  const ctx = new Context();
  await ctx.plugin(SessionStore);
  await ctx.plugin(PersistedSessionDataService);
  await ctx.plugin(SessionProjectionRegistry);
  const host = createRequire(resolve('../../scripts/host/package.json'));
  for (const name of ['llm', 'system-prompt', 'tools', 'tool-registry-native', 'agent', 'agent-loop']) {
    const plugin = host('@deepseek-ai/dsh-' + name);
    await ctx.plugin(plugin.default ?? plugin, {});
  }
  return ctx;
}
