/** Fold the two RC2 Inbox lists by position. Even an unrelated or inherited
 * insertion occupies a slot. No removal outcome means a claim, and returning
 * that claim to the queue is a new insertion of the very same ID. */
export function foldDelivery(events, select) {
    const queues = { 'next-step': [], 'next-turn': [] };
    const results = new Map();
    const recorded = new Set();
    let pending = new Set();
    let interrupted = new Set();
    let turn;
    for (const [index, event] of events.entries()) {
        switch (event.type) {
            case 'agent/inbox/spliced': {
                const { target, start, removedCount, inserted, outcome } = event.data;
                const added = inserted.map(item => select(item, event, index) ? String(item.id) : undefined);
                const removed = queues[target].splice(start, removedCount ?? 0, ...added);
                for (const id of removed) {
                    if (!id)
                        continue;
                    if (outcome === 'canceled') {
                        pending.delete(id);
                        interrupted.delete(id);
                        results.set(id, 'withdrawn');
                    }
                    else {
                        pending.add(id);
                        results.set(id, 'claimed');
                    }
                }
                for (const id of added) {
                    if (!id)
                        continue;
                    pending.delete(id);
                    interrupted.delete(id);
                    results.set(id, 'queued');
                }
                break;
            }
            case 'user/message':
                if (select(event.data, event, index)) {
                    results.set(event.data.id, 'user');
                    recorded.add(event.data.id);
                }
                break;
            case 'step/start':
                pending.clear();
                break;
            case 'turn/start':
                turn = event.data?.turn;
                recorded.clear();
                break;
            case 'turn/end':
                if (turn !== undefined && turn !== event.data?.turn)
                    break;
                if (turn !== undefined) {
                    for (const id of recorded)
                        if (results.get(id) === 'user')
                            results.set(id, 'ended');
                }
                turn = undefined;
                interrupted = event.data?.reason?.kind === 'interrupted' ? pending : new Set();
                pending = new Set();
                break;
            case 'session/end-seed':
                if (event.data.inherited) {
                    pending.clear();
                    interrupted.clear();
                }
                break;
        }
    }
    return { results, unsettled: [...pending, ...interrupted] };
}
//# sourceMappingURL=delivery.js.map