import type { Context } from '@deepseek-ai/cordis';
import { SessionId, type SessionHeaderMeta } from '@deepseek-ai/dsh-session';
import SessionStore from '@deepseek-ai/dsh-session-store';
import PersistedSessionDataService from '@deepseek-ai/dsh-session-data-persisted';

/** Use the host's data service without a disk backend. Each context owns its
 * sessions and detaches them before closing their data. */
export async function testSession(ctx: Context, id: string, meta?: SessionHeaderMeta) {
  if (!ctx.get('sessions')) await ctx.plugin(SessionStore);
  if (!ctx.get('sessionData')) await ctx.plugin(PersistedSessionDataService);
  const data = await ctx.sessionData.create(SessionId(id), meta);
  ctx.effect(() => () => data.close());
  const session = ctx.sessions.prepare(data, { mode: 'create' });
  await data.flush();
  ctx.effect(() => ctx.sessions.enter(session));
  ctx.sessions.announce(session);
  return session;
}
