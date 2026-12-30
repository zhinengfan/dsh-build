import { RESYNC_CONTROL_SEQ } from '../types.js';
const NOTICE_BYTES = 64 * 1024;
/** RC2 returns whole UTF-8 chunks, even when the requested offset is inside one. */
function suffix(chunk, from) {
    if (chunk.at >= from)
        return chunk;
    const bytes = Buffer.from(chunk.text);
    let start = from - chunk.at;
    while (start < bytes.length && (bytes[start] & 0xc0) === 0x80)
        start++;
    if (start >= bytes.length)
        return;
    // A loss marker belongs to the original boundary, not to the overlapping suffix.
    return { at: chunk.at + start, text: bytes.subarray(start).toString('utf8'),
        ...(chunk.channel && { channel: chunk.channel }) };
}
function delta(read, from) {
    const chunks = [];
    let cursor = from;
    for (const original of read.chunks) {
        const chunk = suffix(original, cursor);
        if (!chunk || !chunk.text)
            continue;
        chunks.push(original.at > cursor ? { ...chunk, gapBefore: true } : chunk);
        cursor = chunk.at + Buffer.byteLength(chunk.text);
    }
    return chunks;
}
function payloadChunks(chunks) {
    return chunks.map(chunk => ({ ...chunk }));
}
function appendNotice(batch, read) {
    const chunks = delta(read, batch.next);
    batch.pulses++;
    batch.next = read.next;
    batch.lossy ||= read.lossy;
    for (const chunk of chunks) {
        batch.chunks.push(chunk);
        batch.bytes += Buffer.byteLength(chunk.text);
        if (chunk.channel)
            batch.channels.add(chunk.channel);
    }
    if (batch.bytes <= NOTICE_BYTES)
        return;
    batch.truncated = true;
    let head = 0;
    while (head + 1 < batch.chunks.length && batch.bytes > NOTICE_BYTES) {
        batch.bytes -= Buffer.byteLength(batch.chunks[head++].text);
    }
    batch.chunks = batch.chunks.slice(head);
    const first = batch.chunks[0];
    const tail = suffix(first, first.at + Math.max(0, batch.bytes - NOTICE_BYTES));
    batch.bytes -= tail.at - first.at;
    batch.chunks[0] = { ...tail, gapBefore: true };
}
/** One explicit reader per window. Notification watermarks never decide where
 * the user starts reading, including after a timeout promotion or rebind. */
export class JobOutput {
    registry;
    caller;
    generation;
    current;
    throttle;
    push;
    warn;
    notified = new Map();
    pending = new Map();
    reader;
    lastWindow = 0;
    constructor(registry, caller, generation, current, throttle, push, warn) {
        this.registry = registry;
        this.caller = caller;
        this.generation = generation;
        this.current = current;
        this.throttle = throttle;
        this.push = push;
        this.warn = warn;
    }
    /** Initial list and off→on both skip bytes written before notices were enabled. */
    reconcile(rows) {
        const window = this.throttle();
        const changed = this.lastWindow !== window;
        if (changed && !window) {
            for (const id of this.pending.keys())
                this.cancelNotice(id);
            this.notified.clear();
        }
        for (const job of rows) {
            // The first model read after settlement can shrink the retained head
            // without advancing the absolute end or emitting another output pulse.
            const reader = this.reader;
            if (reader?.job.id === job.id && (reader.next < job.output.total || reader.earliest < job.output.earliest)) {
                this.scheduleRead();
            }
            if (!window || job.owner !== this.caller || !['running', 'stopping'].includes(job.status))
                continue;
            if (!this.lastWindow || !this.notified.has(job.id))
                this.notified.set(job.id, job.output.total);
            const pending = this.pending.get(job.id);
            if (changed && pending)
                this.scheduleNotice(job.id, pending, window);
        }
        this.lastWindow = window;
    }
    registered(job, promoted) {
        if (!this.throttle() || job.owner !== this.caller || this.notified.has(job.id))
            return;
        // A promoted tool result is formatted text with no raw end coordinate.
        // Leave that prefix in the explicit retained-output reader.
        this.notified.set(job.id, promoted ? job.output.total : 0);
        if (!promoted && job.output.total)
            this.output(job, job.output.total);
    }
    output(job, total) {
        if (this.reader?.job.id === job.id && total > this.reader.next)
            this.scheduleRead();
        if (job.owner !== this.caller)
            return;
        const from = this.notified.get(job.id);
        if (from === undefined || total <= from)
            return;
        const window = this.throttle();
        if (!window) {
            this.cancelNotice(job.id);
            this.notified.set(job.id, total);
            return;
        }
        const batch = this.readNotice(job.id, from);
        if (batch && !batch.timer)
            this.scheduleNotice(job.id, batch, window);
    }
    settled(event) {
        const { job } = event;
        if (this.reader?.job.id === job.id)
            this.readDetail(this.reader);
        const from = this.notified.get(job.id);
        if (job.owner === this.caller && this.throttle()) {
            if (from !== undefined && from < job.output.total)
                this.readNotice(job.id, from);
            this.flushNotice(job, event);
        }
        this.cancelNotice(job.id);
        this.notified.delete(job.id);
    }
    follow(job, requestId) {
        if (this.reader?.requestId === requestId)
            return;
        this.close();
        const reader = this.reader = { job, requestId, earliest: 0, next: 0 };
        this.readDetail(reader);
    }
    close(requestId) {
        if (requestId !== undefined && requestId !== this.reader?.requestId)
            return;
        clearTimeout(this.reader?.timer);
        this.reader = undefined;
    }
    remove(id) {
        this.cancelNotice(id);
        this.notified.delete(id);
        if (this.reader?.job.id === id)
            this.close();
    }
    dispose() {
        this.close();
        for (const id of this.pending.keys())
            this.cancelNotice(id);
        this.notified.clear();
    }
    scheduleRead() {
        const reader = this.reader;
        if (!reader || reader.timer)
            return;
        // Bound the IPC rate for chatty producers. Settlement drains immediately.
        reader.timer = setTimeout(() => this.readDetail(reader), 100);
        reader.timer.unref?.();
    }
    readDetail(reader) {
        clearTimeout(reader.timer);
        reader.timer = undefined;
        const { job, requestId, next: from } = reader;
        if (this.reader !== reader || !this.current(job.id))
            return;
        const identity = { sessionId: this.caller, generation: this.generation, jobId: job.id, requestId };
        try {
            const fresh = this.registry.get(job.id, this.caller);
            if (fresh.attached || fresh.id !== job.id || fresh.owner !== job.owner || fresh.startedAt !== job.startedAt) {
                throw new Error('job changed');
            }
            const read = this.registry.readAt(job.id, from, this.caller);
            if (read.next < from || this.reader !== reader)
                return;
            this.push({
                seq: RESYNC_CONTROL_SEQ, control: true, kind: 'job_detail_output',
                payload: { ...identity, fromTotal: from, toTotal: read.next, earliest: fresh.output.earliest,
                    chunks: payloadChunks(delta(read, from)), lossy: read.lossy },
            });
            reader.earliest = fresh.output.earliest;
            reader.next = read.next;
        }
        catch (error) {
            this.warn?.('job detail read failed: ' + String(error));
            this.push({ seq: RESYNC_CONTROL_SEQ, control: true, kind: 'job_detail_output',
                payload: { ...identity, fromTotal: from, toTotal: from, failed: true } });
        }
    }
    readNotice(id, from) {
        let read;
        try {
            read = this.registry.readAt(id, from, this.caller);
        }
        catch (error) {
            this.warn?.('job output read failed: ' + String(error));
            // Keep the same cursor on a transient failure, including for the final drain.
            try {
                this.registry.get(id, this.caller);
            }
            catch {
                this.remove(id);
            }
            return;
        }
        if (read.next < from)
            return;
        this.notified.set(id, read.next);
        if (!read.chunks.length && !read.lossy)
            return;
        const batch = this.pending.get(id) ?? {
            startedAt: Date.now(), from, next: from, chunks: [], bytes: 0,
            channels: new Set(), pulses: 0, lossy: false, truncated: false,
        };
        appendNotice(batch, read);
        this.pending.set(id, batch);
        return batch;
    }
    cancelNotice(id) {
        clearTimeout(this.pending.get(id)?.timer);
        this.pending.delete(id);
    }
    scheduleNotice(id, batch, window) {
        clearTimeout(batch.timer);
        batch.timer = setTimeout(() => {
            const job = this.current(id);
            if (job?.owner !== this.caller || !this.throttle()) {
                this.cancelNotice(id);
                return;
            }
            this.flushNotice(job);
        }, Math.max(0, batch.startedAt + window - Date.now()));
        batch.timer.unref?.();
    }
    flushNotice(job, event) {
        const batch = this.pending.get(job.id);
        this.cancelNotice(job.id);
        const total = this.notified.get(job.id) ?? job.output.total;
        const payload = {
            sessionId: this.caller, generation: this.generation, jobId: job.id, jobKind: job.kind,
            jobOwner: this.caller, jobLabel: job.description?.trim() || job.label,
            chunks: payloadChunks(batch?.chunks ?? []), fromTotal: batch?.from ?? total, toTotal: total,
            lossy: batch?.lossy ?? false,
            channels: ['stdout', 'stderr', 'log'].filter(channel => batch?.channels.has(channel)),
        };
        if (batch && batch.pulses > 1)
            payload.coalesced = batch.pulses;
        if (batch?.truncated)
            payload.truncatedHead = true;
        if (event) {
            if (job.output.spillPaths?.length)
                payload.spillPaths = [...job.output.spillPaths];
            payload.settled = {
                status: job.status, cause: event.cause, awaited: event.awaited, startedAt: job.startedAt,
                ...(job.finishedAt !== undefined && { finishedAt: job.finishedAt }),
                ...(job.exitCode !== undefined && { exitCode: job.exitCode }),
                ...(job.detail !== undefined && { detail: job.detail }),
            };
        }
        this.push({ seq: RESYNC_CONTROL_SEQ, kind: 'job_output', payload, control: true });
    }
}
//# sourceMappingURL=job-output.js.map