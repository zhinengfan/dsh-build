import { t } from '../i18n.js';
const INDEX_RECHECK_MS = [400, 1_000, 2_500];
function excerpt({ snippet, highlights }) {
    if (typeof snippet !== 'string') {
        return typeof snippet === 'number' || typeof snippet === 'boolean' ? { snippet: String(snippet) } : {};
    }
    if (!Array.isArray(highlights) || !highlights.length)
        return { snippet };
    const segments = [];
    const splitsPair = (at) => snippet.charCodeAt(at - 1) >= 0xd800 && snippet.charCodeAt(at - 1) <= 0xdbff
        && snippet.charCodeAt(at) >= 0xdc00 && snippet.charCodeAt(at) <= 0xdfff;
    let offset = 0;
    for (const range of highlights) {
        if (!range || !Number.isSafeInteger(range.start) || !Number.isSafeInteger(range.end)
            || range.start < offset || range.start >= range.end || range.end > snippet.length
            || splitsPair(range.start) || splitsPair(range.end))
            return { snippet };
        if (range.start > offset)
            segments.push({ text: snippet.slice(offset, range.start) });
        segments.push({ text: snippet.slice(range.start, range.end), highlight: true });
        offset = range.end;
    }
    if (offset < snippet.length)
        segments.push({ text: snippet.slice(offset) });
    return { segments };
}
function searchHit({ sessionId, match }) {
    return {
        sessionId, field: match.field,
        ...(match.seq !== null && Number.isSafeInteger(match.seq) && match.seq >= 0 ? { seq: match.seq } : {}),
        ...(Number.isSafeInteger(match.time) && match.time >= 0 && match.time <= 8.64e15 ? { time: match.time } : {}),
        ...excerpt(match),
    };
}
/** One picker query. Only a visible picker can ask for another page or a timed index recheck. */
export class ResumeSearch {
    ctx;
    scopeIncomplete;
    signal;
    publish;
    hits = new Map();
    allowed;
    request;
    next;
    retries = 0;
    paged = false;
    constructor(ctx, request, scopeIncomplete, signal, publish) {
        this.ctx = ctx;
        this.scopeIncomplete = scopeIncomplete;
        this.signal = signal;
        this.publish = publish;
        this.allowed = new Set(request.includeSessionIds);
        for (const id of request.excludeSessionIds ?? [])
            this.allowed.delete(id);
        this.request = { ...request, excludeSessionIds: request.excludeSessionIds ?? [] };
    }
    matches(query, ids, followUp) {
        if (this.next && !(followUp === 'more' ? this.next.hasMore : this.next.retryAfterMs))
            return false;
        const original = this.request.includeSessionIds;
        return this.request.query === query && original.length === ids.length && original.every((id, i) => id === ids[i]);
    }
    send(status) {
        if (!this.signal.aborted)
            this.publish({
                items: [...this.hits.values()], ...(this.scopeIncomplete ? { scopeIncomplete: true } : {}), ...status,
            });
    }
    async read(followUp) {
        if (this.signal.aborted)
            return;
        if (followUp === 'more') {
            if (!this.next?.hasMore)
                return;
            this.paged = true;
            this.request = {
                ...this.request, excludeSessionIds: [...new Set([...this.request.excludeSessionIds, ...this.hits.keys()])],
            };
        }
        else if (followUp === 'retry') {
            if (!this.next?.retryAfterMs)
                return;
            this.retries++;
        }
        else {
            if (!this.allowed.size)
                return this.send({ complete: true, hasMore: false });
            this.send({ building: true });
        }
        // Consume both choices synchronously, before the provider can yield.
        this.next = undefined;
        const before = this.hits.size;
        const rechecked = followUp === 'retry' ? new Set() : undefined;
        let done;
        try {
            const service = this.ctx.get('sessionSearch');
            const capabilities = service?.capabilities();
            if (!service || !capabilities?.enabled || !capabilities.indexedFields?.length
                || !Number.isSafeInteger(capabilities.maxLimit) || capabilities.maxLimit <= 0) {
                return this.send({ error: t('resume.search.unavailable') });
            }
            this.request = { ...this.request, limit: capabilities.maxLimit };
            // Full replacements grow geometrically. A stream of N singleton frames
            // copies O(N) items, while the first new hit still paints immediately.
            let threshold = before + 1;
            for await (const frame of service.stream(this.request, { signal: this.signal, ...(followUp ? { continuation: true } : {}) })) {
                if (this.signal.aborted)
                    return;
                if (frame.type === 'done') {
                    done = frame;
                    break;
                }
                for (const item of frame.items) {
                    if (!this.allowed.has(item.sessionId))
                        continue;
                    rechecked?.add(item.sessionId);
                    if (!this.hits.has(item.sessionId))
                        this.hits.set(item.sessionId, searchHit(item));
                }
                if (this.hits.size >= threshold) {
                    this.send({ building: true });
                    threshold = this.hits.size * 2;
                }
            }
        }
        catch {
            // The diagnostic may include private query or event text.
            return this.send({ error: t('resume.search.failed') });
        }
        if (this.signal.aborted)
            return;
        if (!done)
            return this.send({ error: t('resume.search.interrupted') });
        const { complete, hasMore, progress } = done;
        if (rechecked && complete && hasMore === false) {
            for (const id of this.hits.keys())
                if (!rechecked.has(id))
                    this.hits.delete(id);
        }
        const stalled = hasMore && (followUp === 'retry' ? !rechecked?.size : this.hits.size === before);
        const status = { complete, hasMore };
        if (stalled)
            status.stalled = true;
        if (complete !== true || typeof hasMore !== 'boolean') {
            switch (progress?.state) {
                case 'indexing': {
                    status.error = t('resume.search.indexing');
                    const delay = INDEX_RECHECK_MS[this.retries];
                    if (!this.paged && !stalled && delay)
                        status.retryAfterMs = delay;
                    const counts = progress.counts;
                    if (counts && Number.isSafeInteger(counts.indexed) && Number.isSafeInteger(counts.total)
                        && counts.indexed >= 0 && counts.indexed <= counts.total) {
                        status.counts = { indexed: counts.indexed, total: counts.total };
                    }
                    break;
                }
                case 'settled':
                    status.error = t('resume.search.gap');
                    break;
                case 'failed':
                    status.error = t('resume.search.indexFailed');
                    break;
                default: status.error = t('resume.search.unknown');
            }
        }
        this.next = { hasMore: hasMore === true && !stalled, retryAfterMs: status.retryAfterMs };
        this.send(status);
    }
}
//# sourceMappingURL=resume-search.js.map