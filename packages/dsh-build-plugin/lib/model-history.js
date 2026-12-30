import { t } from './i18n.js';
export const MODEL_HISTORY_TOOLS = [
    'session_search', 'session_event_search', 'session_trace', 'session_event_trace', 'session_event_read',
];
export function isModelHistoryTool(name) {
    return MODEL_HISTORY_TOOLS.some(tool => tool === name);
}
function resultText(content) {
    if (!Array.isArray(content) || content.length !== 1)
        return;
    const block = content[0];
    if (block?.type === 'text' && typeof block.text === 'string')
        return block.text;
}
// Redact at the presentation boundary so copy, debug and the reader cannot
// distinguish a missing session from one outside the caller's scope.
export function historyFailureView(name, result, historyProgram = false) {
    if (!result.isError)
        return;
    let message;
    if (isModelHistoryTool(name)) {
        message = historyFailureMessage(result.error?.code)
            ?? historyFailureMessage(resultText(result.content)?.replace(/^Error: /, ''))
            ?? t('history.search_failed');
    }
    else if (historyProgram && result.error?.code === 'CODE_RUN_FAILED') {
        // An unhandled PTC binding rejection also appears in the outer result,
        // with a stack and optional captured output below the exception header.
        const first = Array.isArray(result.content) ? result.content[0] : undefined;
        if (first?.type === 'text' && typeof first.text === 'string') {
            const reason = /^Error: code run failed \(exception\): ToolCallError: ([^\r\n]+)/.exec(first.text)?.[1];
            message = historyFailureMessage(reason);
        }
        message ??= t('history.search_failed');
    }
    else if (name === undefined) {
        // A detached result can identify the history service by code alone.
        // Never classify an unpaired tool by its free-form output.
        message = historyFailureMessage(result.error?.code);
    }
    if (!message)
        return;
    return { card: 'generic', title: name ?? 'tool', content: [{ type: 'text', text: message }] };
}
function historyFailureMessage(reason) {
    switch (reason) {
        case 'SESSION_QUERY_TOOL_UNAUTHORIZED':
        case 'SESSION_QUERY_SESSION_NOT_FOUND':
        case 'SESSION_SEARCH_SESSION_NOT_FOUND':
        case 'session target is outside the caller workspace':
        case 'cross-session search is unavailable because the caller session has no workspace':
        case 'session was not found':
        case 'session was not found in the search index':
            return t('history.unavailable');
        case 'SESSION_QUERY_INDEX_FAILED':
        case 'SESSION_QUERY_SEARCH_DISABLED':
        case 'SESSION_SEARCH_INDEX_FAILED':
        case 'SESSION_SEARCH_DISABLED':
        case 'SESSION_SEARCH_CLOSED':
        case 'SESSION_SEARCH_SOURCE_UNAVAILABLE':
        case 'session search index is unavailable':
        case 'session search is disabled in this deployment':
        case 'session search is unavailable in this deployment':
            return t('history.search_failed');
    }
}
// The host returns plain text, not structured hits. Match only its frame,
// never labels inside snippets, neighboring summaries or event JSON.
const incomplete = '\n\nThe search index covers only part of the stored history. Some matches may be missing.';
const capped = '\n\nResult cap reached. Narrow the query or add filters to find additional matches.';
function shortId(id) {
    return Array.from(id.replace(/^session-/, '')).slice(0, 8).join('');
}
function searchSummary(name, text) {
    const partial = text.endsWith(incomplete);
    if (partial)
        text = text.slice(0, -incomplete.length);
    const limited = text.endsWith(capped);
    if (limited)
        text = text.slice(0, -capped.length);
    const sessions = name === 'session_search';
    const target = sessions ? undefined : /^Session (\S+) — [^\n]*\n\n([\s\S]+)$/.exec(text);
    const body = sessions ? text : target?.[2];
    if (!body)
        return;
    const empty = body === (sessions ? 'No prior session matches found.' : 'No prior event matches found.');
    const header = sessions ? /^Session search results \(([1-9]\d*)\):\n\n1\. Session / : /^Event search results \(([1-9]\d*)\):\n1\. /;
    const count = empty ? 0 : Number(header.exec(body)?.[1]);
    if (!Number.isSafeInteger(count))
        return;
    const summary = count ? t('history.matches', { count }) : t(partial ? 'history.partial_empty' : 'history.empty');
    const notice = [partial && t('history.partial'), limited && t('history.limit')].filter(Boolean).join(' · ');
    const preview = [];
    if (count && sessions) {
        const hit = /^(\d+)\. Session (\S+) — ([^\n]*)\n   Created: (\d{4}-\d\d-\d\d)T[^\n]+\n   Parent: [^\n]*\n   Match: [^\n|]+ \| ([^\n|]+) \| ([^\n]+)\n   Snippet: ([^\n]*)/gm;
        let seen = 0;
        for (const [, number, id, title, date, field, time, snippet] of body.matchAll(hit)) {
            seen++;
            if (!id || !time || Number(number) !== seen)
                return;
            if (seen > 2)
                continue;
            const stamp = time.startsWith(date + 'T') ? time.slice(11) : time;
            preview.push(`${date} · ${shortId(id)} · ${title}`, `${stamp} · ${field} · ${snippet}`);
        }
        if (seen !== count)
            return;
    }
    else if (count) {
        const hit = /^(\d+)\. (seq \d+|title) \| ([^\n|]+) \| ([^\n]+)\n   Snippet: ([^\n]*)/gm;
        let seen = 0;
        for (const [, number, location, field, time, snippet] of body.matchAll(hit)) {
            seen++;
            if (Number(number) !== seen)
                return;
            if (seen <= 2)
                preview.push(`${location} · ${field} · ${snippet} · ${time}`);
        }
        if (seen !== count)
            return;
    }
    return { summary, preview, notice, target: target?.[1] };
}
export function historyResultView(name, result, callerId) {
    if (result.isError)
        return;
    const text = resultText(result.content);
    if (!text)
        return;
    let title = t(`history.${name}`);
    let sessionHistory = {};
    if (name === 'session_search' || name === 'session_event_search') {
        const search = searchSummary(name, text);
        if (!search)
            return;
        title += ` · ${search.summary}`;
        if (search.target) {
            title += ' · ' + (search.target === callerId ? t('history.before_step') : shortId(search.target));
        }
        sessionHistory = { preview: search.preview, notice: search.notice };
    }
    else {
        const frame = {
            session_trace: /^Session (\S+) — [^\n]*\nCreated: [^\n]+\nAvailability: /,
            session_event_trace: /^Session (\S+) — [^\n]*\nTarget: seq (\d+) \| /,
            session_event_read: /^Session (\S+) — [^\n]*\nTarget event seq (\d+):\n```json\n/,
        }[name].exec(text);
        if (!frame?.[1])
            return;
        title += ' · ' + shortId(frame[1]) + (frame[2] ? ' #' + frame[2] : '');
        if (name === 'session_event_read' && /\n```\n\n(?:Before|After):\n/.test(text)) {
            title += ' · ' + t('history.neighbors');
        }
    }
    return { card: 'generic', kind: 'other', title, sessionHistory, content: [{ type: 'text', text }] };
}
//# sourceMappingURL=model-history.js.map