import { t } from '../i18n.js';
export async function streamResumeSearch(ctx, query, includeSessionIds, incompleteScope, signal, publish) {
    const allowed = new Set(includeSessionIds);
    const hits = new Map();
    const items = () => Array.from(hits, ([sessionId, snippet]) => ({ sessionId, snippet }));
    const finish = (error) => {
        if (!signal.aborted)
            publish({ items: items(), ...(error ? { error } : {}) });
    };
    if (signal.aborted)
        return;
    if (!allowed.size)
        return finish(incompleteScope ? t('resume.search.scope') : undefined);
    publish({ items: [], building: true });
    try {
        const service = ctx.get('sessionSearch');
        const capabilities = service?.capabilities();
        if (!service || !capabilities?.enabled)
            return finish(t('resume.search.unavailable'));
        const limit = capabilities.maxLimit;
        while (!signal.aborted) {
            const excludeSessionIds = [...hits.keys()];
            let done;
            for await (const frame of service.stream({ query, includeSessionIds, excludeSessionIds, limit }, { signal, ...(excludeSessionIds.length ? { continuation: true } : {}) })) {
                if (signal.aborted)
                    return;
                if (frame.type === 'done') {
                    done = frame;
                    break;
                }
                for (const { sessionId, match } of frame.items) {
                    if (allowed.has(sessionId) && !hits.has(sessionId))
                        hits.set(sessionId, match.snippet);
                }
                publish({ items: items(), building: true });
            }
            if (!done || done.progress?.state === 'failed')
                return finish(t('resume.search.failed'));
            if (!done.complete)
                return finish(done.progress?.state === 'indexing'
                    ? t('resume.search.indexing') : t('resume.search.gap'));
            if (!done.hasMore)
                return finish(incompleteScope ? t('resume.search.scope') : undefined);
            if (hits.size === excludeSessionIds.length)
                return finish(t('resume.search.more'));
        }
    }
    catch {
        // Provider diagnostics can contain the query or indexed content.
        finish(t('resume.search.failed'));
    }
}
//# sourceMappingURL=resume-search.js.map