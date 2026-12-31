import { currentLiveEntryOf } from './state.js';
export function projectionFor(state) {
    const entry = currentLiveEntryOf(state);
    if (!entry)
        throw new Error('No active submission queue');
    return entry.queueProjection;
}
function activeRow(row) {
    return row.kind !== 'context' && row.kind !== 'reply' && row.phase !== 'host-claimed';
}
export function isOrdinaryRow(row) {
    return activeRow(row) && row.phase !== 'dispatch-unknown';
}
export function clearableRows(items) {
    return items.filter(row => isOrdinaryRow(row) && row.cancellable
        && (row.phase === 'staged' || row.phase === 'host-queued'));
}
/**
 * How long a claimed identity stays visible as a receipt. Short on purpose: the
 * claim can still return to the queue before the step opens. No ghost action row
 * may linger. 0 disables the receipt entirely (tests that pin snapshots).
 */
export const CLAIM_RECEIPT_MS = 1200;
/**
 * snapshots carry the full text only for ordinary
 * messages. A very large paste stays out of every queue snapshot and is
 * fetched once when the user opens the full-text viewer (`queue-view`), so a
 * queue change never re-sends a multi-megabyte control payload. The threshold
 * is in UTF-16 code units (JS string length).
 */
export const QUEUE_SNAPSHOT_TEXT_MAX = 16 * 1024;
export class SubmissionQueueProjection {
    metadata = new Map();
    versions = new WeakMap();
    revision = 0;
    mutations = new WeakSet();
    uncertain = new WeakMap();
    /** Host messages are immutable. The boundary bit also invalidates a
     * selection when the same message moves between the two queues. */
    version(record, boundary = 0) {
        let revision = this.versions.get(record);
        if (revision === undefined) {
            revision = ++this.revision * 2;
            this.versions.set(record, revision);
        }
        return revision + boundary;
    }
    matches(row, message) {
        return this.version(message, row.phase === 'host-stepped' ? 1 : 0) === row.revision;
    }
    changing(agent) {
        return this.mutations.has(agent);
    }
    /** Fold the synchronous discard/insert pair before publishing a snapshot. */
    mutate(agent, work) {
        this.mutations.add(agent);
        try {
            return work();
        }
        finally {
            this.mutations.delete(agent);
        }
    }
    retainDispatch(agent, message, from, beforeSteer = false) {
        const rows = this.uncertain.get(agent) ?? new Map();
        rows.set(message.id, { message, from, beforeSteer });
        this.uncertain.set(agent, rows);
    }
    uncertainDispatch(agent, id) {
        return this.uncertain.get(agent)?.get(id);
    }
    uncertainIds(agent) {
        return [...(this.uncertain.get(agent)?.keys() ?? [])];
    }
    settledDispatch(agent, id) {
        this.uncertain.get(agent)?.delete(id);
    }
    inserted(agent, id) {
        this.settledDispatch(agent, id);
        if (this.claimed.delete(id))
            this.claimsChanged?.();
    }
    /**
     * Real claim receipts: identity → what the host has taken, possibly temporarily. Kept
     * separately from `metadata` because the host removes the identity before
     * announcing the claim; the receipt is dropped on the next snapshot after
     * `CLAIM_RECEIPT_MS` (and immediately on discard).
     */
    claimed = new Map();
    claimsChanged;
    /** The projection survives a session switch. Receipts and their next wake-up
     * belong only to the window that observed the claims. */
    watchClaims(refresh) {
        let timer;
        const schedule = () => {
            clearTimeout(timer);
            timer = undefined;
            let first = Infinity;
            for (const receipt of this.claimed.values())
                first = Math.min(first, receipt.at);
            if (first === Infinity)
                return;
            const wake = setTimeout(() => {
                if (timer !== wake)
                    return;
                this.pruneClaims();
                schedule();
                refresh();
            }, first + CLAIM_RECEIPT_MS - Date.now());
            wake.unref();
            timer = wake;
        };
        this.claimsChanged = schedule;
        return () => {
            if (this.claimsChanged !== schedule)
                return;
            this.claimsChanged = undefined;
            clearTimeout(timer);
            timer = undefined;
            this.claimed.clear();
        };
    }
    register(id, kind, summary, text) {
        if (id.length === 0)
            return;
        this.metadata.set(id, { kind, summary: boundedSummary(summary), text });
    }
    /** 编辑回装时解析 staged 条目的完整文本。 */
    textOf(id) {
        return this.metadata.get(id)?.text;
    }
    /**
     * Capture a live row's presentation metadata before a host mutation. The
     * lifecycle's public `agent/inbox/discarded` listener forgets metadata
     * synchronously during `inbox.remove`, so a caller that re-labels the same
     * identity after a remove must carry the captured kind/summary itself.
     */
    rowMetadata(id) {
        const meta = this.metadata.get(id);
        return meta === undefined ? undefined : { kind: meta.kind, summary: meta.summary };
    }
    /**
     * Relabel a live row after the host reports its actual pending target. The
     * registered summary/text stay (they describe the same message); only the
     * kind changes, e.g. a steer re-routed to next-turn during an abort must not
     * keep presenting as an in-turn steer. Without prior metadata the fallback
     * summary is registered so the row is still readable.
     */
    retype(id, kind, fallbackSummary) {
        const meta = this.metadata.get(id);
        if (meta === undefined) {
            this.register(id, kind, fallbackSummary);
            return;
        }
        this.metadata.set(id, { ...meta, kind });
    }
    forget(id) {
        this.metadata.delete(id);
    }
    discard(id, message) {
        // Even a same-object reinsertion is a new queue entry.
        if (message)
            this.versions.delete(message);
        this.forget(id);
        if (this.claimed.delete(id))
            this.claimsChanged?.();
    }
    /**
     * Record a REAL `agent/inbox/claimed` notification for one identity. Called
     * from the lifecycle listener (and from our own dispatch when the claim
     * arrives while `followup`/`steer` throws). The row becomes a read-only
     * 已取走 receipt for `CLAIM_RECEIPT_MS`.
     */
    noteClaim(id, message, at = Date.now()) {
        if (id.length === 0)
            return;
        // Producer messages have their own receipts.
        if (!isUserQueueRow(message))
            return;
        this.versions.delete(message);
        const meta = this.metadata.get(id);
        const kind = meta?.kind ?? inferKind(message);
        const summary = kind === 'image' && meta ? meta.summary : messageSummary(message);
        this.claimed.set(id, { kind, summary, at });
        this.metadata.delete(id);
        this.claimsChanged?.();
    }
    /** Drop an expired receipt (or all of them). */
    pruneClaims(now = Date.now(), ttlMs = CLAIM_RECEIPT_MS) {
        for (const [id, receipt] of this.claimed) {
            if (ttlMs <= 0 || now - receipt.at >= ttlMs)
                this.claimed.delete(id);
        }
    }
    /** Test/diagnostic view of the live receipts. */
    claimReceipts(now = Date.now()) {
        this.pruneClaims(now);
        return [...this.claimed.entries()].map(([id, receipt]) => ({
            id,
            kind: receipt.kind,
            summary: receipt.summary,
        }));
    }
    pendingCount(agent, lane) {
        const ids = new Set(lane.snapshot().map(item => item.id));
        if (agent) {
            for (const message of [...agent.inbox?.nextStep ?? [], ...agent.inbox?.nextTurn ?? []]) {
                if (isUserQueueRow(message))
                    ids.add(message.id);
            }
            for (const id of this.uncertainIds(agent))
                ids.add(id);
        }
        return ids.size;
    }
    /** Hidden drivers have no UI listener for claim/discard notifications.
     * The actual Inbox and staging lane replace all stale display metadata. */
    reconcile(agent, lane) {
        const retained = new Set(lane.snapshot().map(item => item.id));
        for (const message of [...agent.inbox?.nextStep ?? [], ...agent.inbox?.nextTurn ?? []]) {
            retained.add(message.id);
        }
        for (const id of this.metadata.keys()) {
            if (!retained.has(id))
                this.metadata.delete(id);
        }
    }
    snapshot(agent, lane) {
        const items = [];
        const seen = new Set();
        const running = agent?.status === 'running' && (!lane || lane.canSteer(agent));
        const appendInbox = (messages, target) => {
            for (const message of messages) {
                const id = messageId(message);
                if (id === undefined || seen.has(id))
                    continue;
                seen.add(id);
                this.inserted(agent, id);
                const phase = target === 'next-step' ? 'host-stepped' : 'host-queued';
                const revision = this.version(message, target === 'next-step' ? 1 : 0);
                if (!isUserQueueRow(message)) {
                    const source = message.source?.kind;
                    items.push({
                        id, revision, phase, kind: source === 'user-question-reply' ? 'reply' : 'context',
                        state: 'queued', summary: '',
                        cancellable: false, editable: false, steerable: false, viewable: false,
                    });
                    continue;
                }
                const meta = this.metadata.get(id);
                const parts = messageTextParts(message);
                const text = parts.texts.join('\n');
                // The presentation boundary is the Inbox target: next-step is a
                // steer, next-turn is a queue even when stale metadata still says
                // `steer` after an abort reroute.
                const kind = target === 'next-step'
                    ? 'steer'
                    : meta?.kind === 'steer'
                        ? inferKind(message)
                        : meta?.kind ?? inferKind(message);
                const textInSnapshot = text.length > 0 && text.length <= QUEUE_SNAPSHOT_TEXT_MAX;
                items.push({
                    id, revision, phase, kind,
                    state: 'queued',
                    summary: kind === 'image' && meta ? meta.summary : messageSummary(message),
                    cancellable: true,
                    steerable: target === 'next-turn' && running,
                    ...(textInSnapshot ? { text } : {}),
                    // A next-turn PURE-TEXT prompt can be replaced in place. Steer rows
                    // are already attached to the current turn; image rows cannot be
                    // losslessly textified; any other merge-extensible block (file, …)
                    // would be silently dropped by the text-only replacement. So the
                    // gate requires every content part to be text, not merely "no
                    // images".
                    editable: target === 'next-turn'
                        && kind === 'prompt'
                        && parts.images === 0
                        && isPlainTextMessage(message)
                        && text.trim().length > 0,
                    viewable: text.length > 0,
                });
            }
        };
        // A staged prompt joins the Inbox at the tail when admission completes.
        // Controlled harnesses may provide only the Agent methods exercised by a
        // test. Production DSH Agents always carry Inbox; missing means there is
        // simply no authoritative queue to project.
        const inbox = agent?.inbox;
        if (inbox !== undefined) {
            // next-step is claimed before next-turn at a step boundary; display that order.
            appendInbox(inbox.nextStep, 'next-step');
            appendInbox(inbox.nextTurn, 'next-turn');
        }
        // A claim is a read-only receipt and may return to the head of next-turn.
        this.pruneClaims();
        for (const [id, receipt] of this.claimed) {
            if (seen.has(id))
                continue;
            seen.add(id);
            items.push({
                id,
                revision: this.version(receipt),
                kind: receipt.kind,
                state: 'running',
                phase: 'host-claimed',
                summary: receipt.summary,
                // A receipt is never actionable: the host owns the identity now.
                cancellable: false,
                steerable: false,
                editable: false,
                viewable: false,
            });
        }
        for (const staged of lane?.snapshot() ?? []) {
            if (seen.has(staged.id))
                continue;
            const meta = this.metadata.get(staged.id);
            if (meta === undefined)
                continue;
            seen.add(staged.id);
            // The lane owns the staged draft. A saved edit updates it in place and
            // the row must show that real content, not a snapshot-time copy.
            const stagedText = staged.text ?? meta.text;
            const stagedTextInSnapshot = stagedText !== undefined
                && stagedText.length > 0
                && stagedText.length <= QUEUE_SNAPSHOT_TEXT_MAX;
            items.push({
                id: staged.id,
                revision: this.version(meta, staged.state === 'running' ? 1 : 0),
                kind: meta.kind,
                state: staged.state === 'queued' ? 'queued' : 'preparing',
                phase: 'staged',
                summary: meta.summary,
                cancellable: staged.state === 'queued' || staged.cancellable === true,
                steerable: false,
                ...(stagedTextInSnapshot ? { text: stagedText } : {}),
                editable: staged.state === 'queued'
                    && meta.kind === 'prompt'
                    && stagedText !== undefined
                    && stagedText.trim().length > 0,
                viewable: stagedText !== undefined && stagedText.length > 0,
            });
        }
        if (agent) {
            for (const [id, original] of this.uncertain.get(agent) ?? []) {
                if (seen.has(id))
                    continue;
                items.push({
                    id, revision: this.version(original), kind: inferKind(original.message),
                    state: 'running', phase: 'dispatch-unknown', summary: messageSummary(original.message),
                    cancellable: false, editable: false, steerable: false, viewable: true,
                });
            }
        }
        // A producer-only Inbox must not open a queue or block a side pane.
        return items.some(row => row.kind !== 'context' && row.kind !== 'reply') ? items : [];
    }
}
export function messageId(message) {
    if (typeof message !== 'object' || message === null)
        return undefined;
    const id = message.id;
    return typeof id === 'string' && id.length > 0 ? id : undefined;
}
/**
 * Read a message's text/image content parts without interpreting them: the
 * queue snapshot and the edit loader both consume this same shape, so the
 * full-text view and edit text can never diverge from the projected message.
 */
export function messageTextParts(message) {
    if (typeof message !== 'object' || message === null)
        return { texts: [], images: 0 };
    const content = message.content;
    if (!Array.isArray(content))
        return { texts: [], images: 0 };
    const texts = [];
    let images = 0;
    for (const part of content) {
        if (typeof part !== 'object' || part === null)
            continue;
        const type = part.type;
        if (type === 'text') {
            const text = part.text;
            if (typeof text === 'string')
                texts.push(text);
        }
        else if (type === 'image') {
            images += 1;
        }
    }
    return { texts, images };
}
/**
 * A row is editable only when EVERY content part is a text block. The live
 * edit replacement is text-only (one `{type:'text'}` part), so a message that
 * also carries a `file` block or any future merge-extensible non-text part
 * would silently lose that part on write-back. Such rows keep `v` (view) but
 * must not advertise `e` (edit).
 */
export function isPlainTextMessage(message) {
    if (typeof message !== 'object' || message === null)
        return false;
    const content = message.content;
    if (!Array.isArray(content))
        return false;
    return content.every((part) => {
        if (typeof part !== 'object' || part === null)
            return false;
        const { type, text } = part;
        return type === 'text' && typeof text === 'string';
    });
}
/** Explicit producer sources, including continued question replies, are
 * read-only. Only historical messages can omit the source entirely. */
export function isUserQueueRow(message) {
    if (typeof message !== 'object' || message === null)
        return false;
    return !Object.hasOwn(message, 'source') || message.source?.kind === 'user';
}
export function isContextInjection(message) {
    return !isUserQueueRow(message);
}
export function messageSummary(message) {
    const { texts, images } = messageTextParts(message);
    const text = texts.join(' ').trim();
    return boundedSummary(`${images > 0 ? `[${images} image] ` : ''}${text || '待处理输入'}`);
}
/** Content-based kind for a row whose local metadata is unavailable. */
export function inferKind(message) {
    if (typeof message !== 'object' || message === null)
        return 'prompt';
    const content = message.content;
    return Array.isArray(content) && content.some((part) => typeof part === 'object' && part !== null && part.type === 'image') ? 'image' : 'prompt';
}
function boundedSummary(value) {
    const oneLine = value.replaceAll(/\s+/g, ' ').trim();
    return oneLine.length <= 120 ? oneLine : `${oneLine.slice(0, 117)}…`;
}
//# sourceMappingURL=submission-queue.js.map