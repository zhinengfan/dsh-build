import type { Context } from '@deepseek-ai/cordis';
import type { SessionId } from '@deepseek-ai/dsh-session';
import type { SessionSearchStreamFrame } from '@deepseek-ai/dsh-session-search';
import { t } from '../i18n.js';

export type SearchSnapshot = {
  items: { sessionId: string; snippet: string }[];
  building?: boolean;
  error?: string;
};

export async function streamResumeSearch(
  ctx: Context,
  query: string,
  includeSessionIds: SessionId[],
  incompleteScope: boolean,
  signal: AbortSignal,
  publish: (snapshot: SearchSnapshot) => void,
): Promise<void> {
  const allowed = new Set(includeSessionIds);
  const hits = new Map<SessionId, string>();
  const items = () => Array.from(hits, ([sessionId, snippet]) => ({ sessionId, snippet }));
  const finish = (error?: string) => {
    if (!signal.aborted) publish({ items: items(), ...(error ? { error } : {}) });
  };
  if (signal.aborted) return;
  if (!allowed.size) return finish(incompleteScope ? t('resume.search.scope') : undefined);
  publish({ items: [], building: true });
  try {
    const service = ctx.get('sessionSearch');
    const capabilities = service?.capabilities();
    if (!service || !capabilities?.enabled) return finish(t('resume.search.unavailable'));
    const limit = capabilities.maxLimit;
    while (!signal.aborted) {
      const excludeSessionIds = [...hits.keys()];
      let done: Extract<SessionSearchStreamFrame, { type: 'done' }> | undefined;
      for await (const frame of service.stream(
        { query, includeSessionIds, excludeSessionIds, limit },
        { signal, ...(excludeSessionIds.length ? { continuation: true } : {}) },
      )) {
        if (signal.aborted) return;
        if (frame.type === 'done') {
          done = frame;
          break;
        }
        for (const { sessionId, match } of frame.items) {
          if (allowed.has(sessionId) && !hits.has(sessionId)) hits.set(sessionId, match.snippet);
        }
        publish({ items: items(), building: true });
      }
      if (!done || done.progress?.state === 'failed') return finish(t('resume.search.failed'));
      if (!done.complete) return finish(done.progress?.state === 'indexing'
        ? t('resume.search.indexing') : t('resume.search.gap'));
      if (!done.hasMore) return finish(incompleteScope ? t('resume.search.scope') : undefined);
      if (hits.size === excludeSessionIds.length) return finish(t('resume.search.more'));
    }
  } catch {
    // Provider diagnostics can contain the query or indexed content.
    finish(t('resume.search.failed'));
  }
}
