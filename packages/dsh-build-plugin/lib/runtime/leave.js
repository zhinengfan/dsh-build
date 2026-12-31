import { createHash } from 'node:crypto';
import { isSettledShellCarrierMessage } from '../shell.js';
import { currentCommand } from './command-attachments.js';
import { foldDelivery } from './delivery.js';
import { decideLeave, openDurableTurnStartSeq } from './resume-guard.js';
import { currentLiveEntryOf, liveTableOf } from './state.js';
// Queue edits keep the row ID. Only a digest of the replacement and its
// attachment references belongs in the short-lived confirmation.
function signature(items) {
    const hash = createHash('sha256');
    for (const item of items)
        hash.update(JSON.stringify([item.id, item.content, item.text]));
    return hash.digest('hex');
}
/** Read all owners synchronously so no event can split the decision and
 * the freeze. A retained source needs only its volatile edits and queue. */
export function inspectLeave(ctx, state, reason, id = state.activeSessionId ?? '', local) {
    const source = currentLiveEntryOf(state);
    const command = source && currentCommand(source.session);
    // Side editors participate in the native side-decision handshake.
    const drafts = local ?? (reason === 'close-side' ? undefined : command?.drafts);
    const transitionInProgress = state.transitionCoordinator?.inProgress;
    const losses = [];
    const add = (id, kind, identity) => {
        losses.push({ id, kind, ...(identity === undefined ? {} : { version: JSON.stringify(identity) }) });
    };
    const all = reason === 'quit';
    const affected = (session) => all || session === id;
    for (const owner of drafts?.formSessions ?? []) {
        if (affected(owner))
            add(owner, 'form', drafts?.draftSignature);
    }
    if (reason === 'switch') {
        try {
            if (source?.queueProjection.pendingCount(source.handle.agent, source.submitLane))
                add(id, 'queue');
        }
        catch {
            add(id, 'unreadable');
        }
        return decideLeave(reason, { transitionInProgress, losses });
    }
    if (reason === 'restore')
        return decideLeave(reason, { transitionInProgress });
    const owners = new Set(drafts?.draftSessions);
    if (!all && drafts?.draftRoots?.includes(id))
        owners.add(id);
    for (const owner of owners) {
        if (affected(owner))
            add(owner, 'draft', [drafts?.draftRevision, drafts?.draftSignature]);
    }
    const seen = new Set();
    const visit = (agent, entry) => {
        if (seen.has(agent))
            return;
        seen.add(agent);
        const owner = entry?.sessionId ?? agent.id;
        try {
            const instance = entry?.instance;
            const staged = entry?.submitLane.snapshot();
            if (staged?.length)
                add(owner, 'queue', [instance, signature(staged)]);
            const events = agent.session?.snapshotEvents?.();
            const turn = events ? openDurableTurnStartSeq(events, entry?.durableTurnLoadWatermark) : null;
            if (agent.status === 'running' || turn !== null) {
                add(owner, 'turn', [instance, turn]);
            }
            const claims = events && foldDelivery(events, () => true).unsettled;
            if (claims?.length)
                add(owner, 'claimed', [instance, claims]);
            const inbox = agent.inbox;
            if (inbox && (inbox.nextTurn.length || inbox.nextStep.length)) {
                const messages = [...inbox.nextStep, ...inbox.nextTurn];
                const revision = [instance, signature(inbox.nextStep), signature(inbox.nextTurn)];
                if (messages.some(isSettledShellCarrierMessage))
                    add(owner, 'shell_result', revision);
                if (messages.some(m => !isSettledShellCarrierMessage(m)))
                    add(owner, 'queue', revision);
            }
            const requests = [
                ...entry?.approvalAnswerer?.pendingKeys?.() ?? [],
                ...entry?.questionBridge?.pendingRequestIds?.() ?? [],
            ];
            if (requests.length)
                add(owner, 'request', [instance, requests]);
            const unresolved = entry?.submissions?.unresolved(currentCommand(agent.session)?.submissionId);
            if (unresolved?.pending.length)
                add(owner, 'pending', [instance, unresolved.pending]);
            const unknown = [...unresolved?.unknown ?? [], ...entry?.queueProjection.uncertainIds(agent) ?? []];
            if (unknown.length)
                add(owner, 'unknown', [instance, unknown]);
            const jobs = ctx.get?.('jobs')?.list(agent.id)
                .filter(job => job.owner === agent.id && (job.status === 'running' || job.status === 'stopping'));
            if (jobs?.length)
                add(owner, 'job', [instance, jobs.map(job => job.id)]);
        }
        catch {
            add(owner, 'unreadable', entry?.instance);
        }
    };
    const inspectPane = (pane, owner) => {
        for (const [key, run] of pane.inlineShells ?? []) {
            if (all || run.sessionId === owner)
                add(run.sessionId, 'shell', key);
        }
        try {
            for (const session of pane.userTerminal?.activeSessionIds() ?? []) {
                if (all || session === owner)
                    add(session, 'terminal');
            }
        }
        catch {
            add(owner, 'unreadable');
        }
    };
    for (const entry of liveTableOf(state).values()) {
        if (affected(entry.sessionId))
            visit(entry.handle.agent, entry);
    }
    inspectPane(state, id);
    for (const { parentId, handle, pane } of state.sideChats?.owned?.() ?? []) {
        if ((!affected(parentId) || reason === 'preset') && !affected(handle.agent.id))
            continue;
        visit(handle.agent, pane && currentLiveEntryOf(pane) || undefined);
        if (pane)
            inspectPane(pane, handle.agent.id);
    }
    if (all || reason === 'delete') {
        try {
            const agents = ctx.get('agents')?.list();
            if (!agents && !all)
                add(id, 'unreadable');
            for (const agent of agents ?? []) {
                if (all || agent.id === id) {
                    visit(agent);
                    continue;
                }
                try {
                    const header = agent.session.header;
                    if (header.origin !== 'subagent')
                        continue;
                    // RC2 keeps the live root even when an intermediate creator has left.
                    const owner = header.parentSession === id ? id : ctx.get('subagents')?.rootOf(agent).id;
                    if (!owner)
                        add(agent.id, 'unreadable');
                    else if (owner === id)
                        visit(agent);
                }
                catch {
                    add(agent.id, 'unreadable');
                }
            }
        }
        catch {
            add(id, 'unreadable');
        }
    }
    return decideLeave(reason, { transitionInProgress, losses });
}
//# sourceMappingURL=leave.js.map