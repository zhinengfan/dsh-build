import { parseCommand } from '@deepseek-ai/dsh-commands';
import { randomUUID } from 'node:crypto';
import { appendPluginRecord, pluginRecordOf } from '@deepseek-ai/dsh-session-store';
import { submitOrdinaryUserMessage } from '../actions/composer.js';
import { t } from '../i18n.js';
import { queryFileReferences } from '../pickers.js';
import { settingsWritePending } from '../config/settings-commit.js';
import { clearUnclaimedQueue } from './queue-actions.js';
import { inspectLeave } from './leave.js';
import { stopInlineShells } from './inline-shell.js';
import { diagnosticText } from './model-diagnostics.js';
import { disposeChatBindings } from './live-entry.js';
import { RESYNC_CONTROL_SEQ, SIDE_CLOSED_RECORD } from '../types.js';
import { attachForkWorkspace, createAgentFork, sideBoundary } from './session-fork.js';
import { createOrResumeAgent } from './session-startup.js';
import { SessionCreationError } from './workspace.js';
import { currentLiveEntryOf, liveTableOf } from './state.js';
import { pushControlNew } from './window-control.js';
import { ownsSubmission } from './submission-receipt.js';
export { sideBoundary };
export class SideChats {
    ctx;
    config;
    state;
    logger;
    bindPane;
    sides = new Map();
    *owned() {
        for (const [parent, side] of this.sides) {
            const handle = side.handle;
            if (!handle)
                continue;
            yield {
                parent, handle, pane: side.pane, opening: side.opening,
                detach: async () => {
                    const failures = [];
                    try {
                        await side.lane;
                    }
                    catch (error) {
                        failures.push(error);
                    }
                    if (this.sides.get(parent) !== side || side.handle !== handle)
                        return;
                    this.sides.delete(parent);
                    try {
                        side.draftQuery?.abort();
                    }
                    catch (error) {
                        failures.push(error);
                    }
                    if (side.pane)
                        side.pane.inputStopped = true;
                    return { pane: side.pane, failures };
                },
            };
        }
    }
    constructor(ctx, config, state, logger, bindPane) {
        this.ctx = ctx;
        this.config = config;
        this.state = state;
        this.logger = logger;
        this.bindPane = bindPane;
    }
    side(parent) {
        let side = this.sides.get(parent);
        if (!side) {
            side = { opening: randomUUID(), lane: Promise.resolve() };
            this.sides.set(parent, side);
        }
        return side;
    }
    window(parent) {
        const window = this.state.deliveredWindow;
        const entry = currentLiveEntryOf(this.state);
        const child = this.sides.get(parent)?.handle;
        if (child && this.state.releases?.has(child))
            return;
        return !this.state.disposed && !this.state.inputStopped && window?.sessionId === parent.id
            && entry?.handle.agent === parent && entry.session === parent.session && !this.state.releases?.has(entry.handle)
            && entry.instance === window.instance ? window : undefined;
    }
    accepts(parent, address) {
        const side = this.sides.get(parent);
        return !!side && side.opening === address.opening && address.parent === parent.id
            && this.window(parent)?.generation === address.generation
            && (address.child == null || side.handle?.agent.id === address.child);
    }
    push(parent, kind, payload = {}) {
        const window = this.window(parent);
        const side = this.sides.get(parent);
        if (window && side)
            pushControlNew(this.state, {
                seq: RESYNC_CONTROL_SEQ, control: true, sessionId: parent.id, kind,
                payload: { ...payload, parent: parent.id, generation: window.generation, opening: side.opening },
            });
    }
    show(parent, side) {
        const fresh = !side.opened && !side.handle;
        side.opened = true;
        const bridge = currentLiveEntryOf(this.state)?.commandBridge;
        const registry = parent.ctx?.get('commands') ?? this.ctx.get('commands');
        const commands = registry && bridge ? bridge.catalog(registry, parent, true, false) : [];
        const unavailable = registry && bridge ? bridge.unavailable(registry, parent, false) : [];
        this.push(parent, 'side_open', { commands, unavailable, fresh });
    }
    open(parent) {
        const window = this.window(parent);
        if (!window)
            return;
        const side = this.side(parent);
        this.show(parent, side);
        side.lane = side.lane.then(async () => {
            if (this.window(parent) !== window || this.sides.get(parent) !== side)
                return;
            await this.restore(parent, side);
            if (this.window(parent) !== window)
                return;
            if (side.handle && !side.pane) {
                await this.preparePane(parent, side, [], () => this.window(parent) === window && this.sides.get(parent) === side);
            }
            else {
                this.snapshot(parent, side);
            }
        }).catch(error => {
            if (this.window(parent) === window)
                this.push(parent, 'side_notice', { message: String(error) });
        });
    }
    command(parent, input, fromSide, line = '/btw ' + input) {
        const window = this.window(parent);
        if (!window)
            return;
        if (!input && !fromSide)
            return this.open(parent);
        const side = this.side(parent);
        if (!input && fromSide) {
            this.push(parent, 'side_hide');
            return;
        }
        if (input !== 'new' && input !== 'close')
            throw new Error(t('side.usage'));
        side.lane = side.lane.then(async () => {
            if (this.window(parent) !== window)
                return;
            await this.restore(parent, side);
            if (this.window(parent) !== window || this.sides.get(parent) !== side)
                return;
            if (!side.opened && !side.handle) {
                if (input === 'new')
                    this.open(parent);
                else
                    this.push(parent, 'command_result', { text: t('side.absent'), outcome: 'warning' });
                return;
            }
            this.challenge(parent, side, { mode: input, line, generation: window.generation, fromSide });
        }).catch(error => this.push(parent, 'command_result', { text: String(error), outcome: 'error' }));
    }
    closeKey(side) {
        const decision = inspectLeave(this.ctx, this.state, 'close-side', side.handle?.agent.id ?? side.opening);
        if (decision.kind === 'block')
            throw new Error(decision.hint);
        return decision.kind === 'confirm' ? decision.key : undefined;
    }
    challenge(parent, side, { mode, line, generation, fromSide }) {
        const request = { id: randomUUID(), mode, line, generation, fromSide };
        const key = this.closeKey(side);
        side.pending = { ...request, key };
        this.push(parent, 'side_decision', { ...request, busy: key !== undefined });
    }
    decide(parent, id, choice) {
        const window = this.window(parent);
        const side = this.sides.get(parent);
        if (!window || !side)
            return;
        side.lane = side.lane.then(async () => {
            const request = side.pending;
            if (!request || request.id !== id || request.generation !== window.generation || this.window(parent) !== window)
                return;
            if (choice === 'cancel') {
                side.pending = undefined;
                return;
            }
            const key = this.closeKey(side);
            if (key !== request.key || (choice === 'apply' && key !== undefined)) {
                this.challenge(parent, side, request);
                return;
            }
            const handle = side.handle;
            if (handle) {
                if (side.pane) {
                    clearUnclaimedQueue(side.pane, { agent: handle.agent });
                    side.pane.inputStopped = true;
                    await stopInlineShells(side.pane);
                    await currentLiveEntryOf(side.pane)?.submitLane.whenIdle();
                }
                handle.agent.cancel({ kind: 'user' });
                await handle.agent.whenIdle();
                await this.ctx.sessions.flush(handle.agent.session);
                appendPluginRecord(parent.session, SIDE_CLOSED_RECORD, { child: handle.agent.id });
                await this.ctx.sessions.flush(parent.session);
                if (side.pane) {
                    side.pane.disposed = true;
                    const failures = disposeChatBindings(side.pane);
                    if (failures.length)
                        this.logger.warn('[dsh-build-tui] closed side view cleanup: ' + diagnosticText(failures.join('; ')));
                }
                try {
                    await handle.dispose();
                }
                catch (error) {
                    this.logger.warn(`[dsh-build-tui] closed side session cleanup: ${String(error)}`);
                }
            }
            side.draftQuery?.abort();
            this.push(parent, 'side_closed');
            this.sides.delete(parent);
            if (request.mode === 'new' && this.window(parent) === window)
                this.open(parent);
        }).catch(error => {
            side.pending = undefined;
            if (side.pane && !side.pane.disposed)
                side.pane.inputStopped = false;
            this.push(parent, 'side_decision_failed', { message: String(error) });
        });
    }
    snapshot(parent, side) {
        const session = side.handle?.agent.session;
        this.push(parent, 'side_snapshot', {
            child: session?.id ?? null, receipt: side.lastLocalReceipt ?? null,
        });
    }
    async existingChild(parent) {
        const query = this.ctx.get('sessionQuery');
        if (!query)
            throw new Error(t('side.unavailable'));
        const closed = new Set(parent.session.snapshotEvents().slice(parent.session.inheritedEventCount)
            .flatMap(event => {
            const record = pluginRecordOf(event);
            if (record?.type !== SIDE_CLOSED_RECORD)
                return [];
            const data = record.data;
            return typeof data?.child === 'string' ? [data.child] : [];
        }));
        return (await query.listSessions())
            .filter(row => row.header.origin === 'side' && row.header.parentSession === parent.id && !closed.has(row.header.id))
            .sort((a, b) => b.header.createdAt - a.header.createdAt)[0]?.header.id;
    }
    async restore(parent, side) {
        if (side.handle)
            return;
        // A failed handoff may not be listed yet. Resume only its exact ID.
        const id = side.target?.id ?? await this.existingChild(parent);
        if (!id)
            return;
        try {
            const handle = await createOrResumeAgent(this.ctx, this.config, this.logger, id);
            const header = handle.agent.session.header;
            if (header.origin !== 'side' || header.parentSession !== parent.id) {
                await handle.dispose();
                throw new Error(t('fork.stale_identity'));
            }
            side.handle = handle;
        }
        catch (cause) {
            if (side.target)
                throw new SessionCreationError(this.ctx, id, cause);
            throw cause;
        }
    }
    async mount(parent, side) {
        const handle = side.handle;
        if (!handle || side.pane)
            return;
        side.draftQuery?.abort();
        side.draftQuery = undefined;
        side.pane = await this.bindPane(handle, events => {
            if (this.sides.get(parent) !== side || side.pane?.disposed
                || liveTableOf(this.state).get(parent.id)?.handle.agent !== parent)
                return;
            // Keep the original view up to date even while a different parent owns the terminal.
            const current = this.state.deliveredWindow;
            if (!current || this.state.disposed)
                return;
            const local = events.filter(event => event.kind !== 'screen_mode');
            for (const event of events) {
                if (event.kind === 'screen_mode' && current.sessionId === parent.id) {
                    pushControlNew(this.state, { ...event, sessionId: current.sessionId });
                }
            }
            if (!local.length)
                return;
            pushControlNew(this.state, {
                seq: RESYNC_CONTROL_SEQ, control: true, sessionId: current.sessionId, kind: 'side_update',
                payload: { parent: parent.id, opening: side.opening, child: handle.agent.id, generation: current.generation, events: local },
            });
        });
    }
    async preparePane(parent, side, prefix, current) {
        try {
            if (!current())
                throw new Error(t('submit.expired'));
            if (!side.handle) {
                if (parent.session.header.origin === 'subagent')
                    throw new Error(t('side.subagent'));
                if (parent.session.header.origin === 'side')
                    throw new Error(t('side.main_action'));
                const cut = sideBoundary(prefix);
                if (cut === undefined)
                    throw new Error(t('side.no_turn'));
                await this.ctx.sessions.flush(parent.session);
                if (!current())
                    throw new Error(t('submit.expired'));
                side.handle = await createAgentFork(this.ctx, this.config, parent.session, cut, 'side', current, target => { side.target = target; });
            }
            if (!current())
                throw new Error(t('submit.expired'));
            if (side.target && !side.attached) {
                await attachForkWorkspace(this.ctx, parent.session, side.target, current);
                side.attached = true;
            }
            if (!current())
                throw new Error(t('submit.expired'));
            if (!side.pane) {
                this.snapshot(parent, side);
                await this.mount(parent, side);
            }
            if (!current())
                throw new Error(t('submit.expired'));
            return side.handle.agent;
        }
        catch (cause) {
            if (side.target && !side.pane && !(cause instanceof SessionCreationError)) {
                throw new SessionCreationError(this.ctx, side.target.id, cause);
            }
            throw cause;
        }
    }
    recipient(parent, opening) {
        const side = this.sides.get(parent);
        return side?.opening === opening && side.pane && !side.pane.disposed ? currentLiveEntryOf(side.pane) : undefined;
    }
    /** A main draft sent with /btw must change the receiving model, never
     * the main one. Reuse the ordinary side command and its claim chain. */
    openRecipientModel(parent, action) {
        const window = this.window(parent);
        const side = this.sides.get(parent);
        const owner = currentLiveEntryOf(this.state);
        const cursor = owner?.submissions.lookup(action.submissionId);
        const address = cursor?.side;
        if (!window || !side || side.pending || !side.pane?.callbacks || side.pane.inputStopped
            || !address?.entry || side.opening !== address.opening || cursor?.settled !== action.attempt
            || cursor.pending || (cursor.result?.acceptance !== 'not-accepted' && !cursor.result?.retainedImages)
            || !action.requestId || !owner?.submissions.canBegin(action.requestId, 1))
            return false;
        const entry = this.recipient(parent, address.opening);
        if (!entry || entry.instance !== address.entry.instance || entry.sessionId !== address.entry.sessionId)
            return false;
        this.show(parent, side);
        this.interact(parent, { type: 'command-submit', line: '/model', submissionId: action.requestId, attempt: 1 }, { parent: parent.id, generation: window.generation, opening: address.opening, child: entry.sessionId });
        return true;
    }
    submitFromMain(parent, action, receipt) {
        const window = this.window(parent);
        const { submissionId, attempt } = action;
        const owner = currentLiveEntryOf(this.state);
        if (!owner || !window)
            return Promise.reject(new Error(t('submit.expired')));
        const ledger = owner.submissions;
        const previous = submissionId ? ledger.lookup(submissionId)?.side : undefined;
        if (previous && previous.opening !== this.sides.get(parent)?.opening) {
            return Promise.reject(new Error(t('submit.expired')));
        }
        const side = this.side(parent);
        const bind = (entry) => attempt === undefined
            || (!!submissionId && ledger.bindSide(submissionId, attempt, side.opening, entry ?? undefined));
        if (!bind())
            return Promise.reject(new Error(t('submit.expired')));
        let cancelled = false;
        receipt?.preparing?.(() => { cancelled = true; return true; });
        const current = () => !cancelled && this.window(parent) === window && this.sides.get(parent) === side
            && side.pending?.generation !== window.generation && !side.pane?.inputStopped && !side.pane?.disposed;
        if (!current())
            return Promise.reject(new Error(t('submit.expired')));
        const prefix = side.handle ? [] : parent.session.snapshotEvents();
        this.show(parent, side);
        const ready = side.lane.then(async () => {
            if (!current())
                throw new Error(t('submit.expired'));
            await this.restore(parent, side);
            const child = await this.preparePane(parent, side, prefix, current);
            const pane = side.pane;
            if (!pane)
                throw new Error(t('side.unavailable'));
            const recipient = currentLiveEntryOf(pane);
            if (!recipient || !bind(recipient))
                throw new Error(t('submit.expired'));
            // Only admission needs a visible drawer. Once both participants are
            // bound the child lane can finish for this pair behind another parent.
            const retained = () => !cancelled && this.sides.get(parent) === side && side.pane === pane
                && ownsSubmission(this.state, owner, parent, window);
            submitOrdinaryUserMessage(this.ctx, pane, this.logger, child, action.text, action.images ?? [], action.submissionId, action.scope === 'text-only' ? 'text-only' : 'queue', action.files, { state: this.state, agent: parent, current: retained }, undefined, receipt);
        });
        side.lane = ready.catch(error => {
            if (current())
                this.push(parent, 'side_notice', { message: error instanceof Error ? error.message : String(error) });
        });
        return ready;
    }
    quotePane(parent, address) {
        if (address.parent !== parent.id || this.window(parent)?.generation !== address.generation)
            return;
        const side = this.sides.get(parent);
        if (!address.child || side?.handle?.agent.id !== address.child || side.pending)
            return;
        return side.pane;
    }
    // The native origin names the root and drawer opening. After mounting, the
    // child owns its requests and receipts, including the first typed line.
    childAction(pane, action) {
        const window = pane.deliveredWindow;
        if (!window || currentLiveEntryOf(pane)?.instance !== window.instance)
            throw new Error(t('submit.expired'));
        const member = action.type === 'member-submit' || action.type === 'member-rename' || action.type === 'member-cancel';
        return { ...action, origin: { ...window, pane: member ? 'member' : 'side' } };
    }
    interact(parent, action, address) {
        if (!parent || parent.id !== address.parent)
            return;
        const window = this.window(parent);
        if (!window || window.generation !== address.generation)
            return;
        const side = this.side(parent);
        if ((address.child && side.handle?.agent.id !== address.child)
            || (address.opening && address.opening !== side.opening))
            return;
        const bound = address.child && side.pane ? currentLiveEntryOf(side.pane) : undefined;
        const { sideWindow: _address, ...inner } = action;
        if (inner.type === 'file-reference-query' && !address.child) {
            if (side.pane)
                return;
            side.draftQuery?.abort();
            side.draftQuery = new AbortController();
            queryFileReferences(this.ctx, this.logger, parent, inner.text, inner.revision, true, side.draftQuery.signal, event => {
                if (this.window(parent) === window && this.sides.get(parent) === side && !side.pane) {
                    this.push(parent, 'side_update', { child: null, events: [event] });
                }
            });
            return;
        }
        if (inner.type === 'submission-model')
            return;
        if (inner.type === 'submission-check' || inner.type === 'submission-cancel') {
            const receipt = side.lastLocalReceipt;
            const cursor = currentLiveEntryOf(this.state)?.submissions.lookup(inner.submissionId);
            const preparing = cursor?.pending === inner.attempt && cursor.preparation?.opening === side.opening;
            if (preparing && inner.type === 'submission-cancel' && cursor.preparation?.cancel())
                return;
            if (receipt?.submissionId === inner.submissionId && receipt.attempt === inner.attempt) {
                this.push(parent, 'side_receipt', receipt);
            }
            else if (!preparing && side.pane?.callbacks) {
                side.pane.callbacks.onAction(this.childAction(side.pane, inner));
            }
            else {
                const instance = side.pane?.deliveredWindow?.instance;
                this.push(parent, 'side_receipt', {
                    submissionId: inner.submissionId, attempt: inner.attempt, ...(instance ? { instance } : {}),
                    status: preparing ? 'pending' : 'unknown',
                });
            }
            return;
        }
        if (inner.type === 'cancel' || inner.type === 'copy') {
            if (side.pane?.callbacks)
                side.pane.callbacks.onAction(this.childAction(side.pane, inner));
            return;
        }
        // Fork/rewind replace the active session. A side drawer has exactly one child identity.
        if (((inner.type === 'model-apply' || inner.type === 'model-pick-model') && inner.scope === 'profile')
            || inner.type === 'config-save' || inner.type.startsWith('agent-preset-') || inner.type === 'team-mode'
            || inner.type === 'quit' || inner.type.startsWith('resume-') || inner.type.startsWith('rewind-')
            || inner.type === 'fork-apply' || inner.type.startsWith('user-terminal-') || inner.type === 'side-open') {
            this.push(parent, 'side_notice', { message: t('side.main_action') });
            return;
        }
        const submits = inner.type === 'command-submit' || inner.type === 'shell-execute' || inner.type === 'submit';
        if (!side.handle && !submits)
            return;
        const id = submits ? inner.submissionId : undefined;
        const attempt = inner.attempt;
        const owner = currentLiveEntryOf(this.state);
        if (!owner || (id !== undefined && (!id || attempt === undefined)))
            return;
        const operation = id && attempt !== undefined ? { submissionId: id, attempt } : undefined;
        const receiptKind = inner.type === 'shell-execute' ? 'shell-submit-rejected'
            : (inner.type === 'command-submit' || inner.type === 'submit') && (inner.files?.length || inner.images?.length)
                ? 'image-submit-rejected' : 'submission-receipt';
        const admission = operation && owner.submissions.begin(operation.submissionId, operation.attempt);
        const finish = admission?.finish;
        if (operation && !finish) {
            if (admission?.reason === 'full' || admission?.reason === 'retired') {
                const instance = side.pane?.deliveredWindow?.instance;
                this.push(parent, 'side_receipt', {
                    ...operation, ...(instance ? { instance } : {}), accepted: false, receiptKind, reason: t('submit.expired'),
                });
                return;
            }
            // Serialize the reply with a local command that may still be opening the drawer.
            side.lane = side.lane.then(() => {
                if (this.sides.get(parent) !== side)
                    return;
                const last = side.lastLocalReceipt;
                if (last?.submissionId === operation.submissionId && last.attempt === operation.attempt) {
                    this.push(parent, 'side_receipt', last);
                }
                else if (owner.submissions.hasSettled(operation.submissionId, operation.attempt)) {
                    this.push(parent, 'side_receipt', { ...operation, status: 'stale' });
                }
                else {
                    const pendingAttempt = owner.submissions.lookup(operation.submissionId)?.pending;
                    if (pendingAttempt && operation.attempt > pendingAttempt) {
                        this.push(parent, 'side_receipt', { ...operation, status: 'pending', pendingAttempt });
                    }
                }
            });
            return;
        }
        let delegated = false;
        let cancelled = false;
        if (operation) {
            owner.submissions.preparing(operation.submissionId, operation.attempt, () => {
                cancelled = true;
                return true;
            }, side.opening);
        }
        const forward = (action) => {
            const pane = side.pane;
            const child = pane && currentLiveEntryOf(pane);
            if (!child || !pane?.callbacks)
                throw new Error(t('side.unavailable'));
            const routed = this.childAction(pane, action);
            if (!operation || !finish) {
                pane.callbacks.onAction(routed);
                return;
            }
            const { submissionId, attempt } = operation;
            if (!owner.submissions.bindSide(submissionId, attempt, side.opening, child))
                throw new Error(t('submit.expired'));
            const unlink = child.submissions.linkParent(submissionId, attempt, finish);
            if (!unlink)
                throw new Error(t('submit.expired'));
            owner.submissions.preparing(submissionId, attempt);
            side.lastLocalReceipt = undefined;
            try {
                if (!pane.callbacks.onAction(routed))
                    throw new Error(t('submit.expired'));
                delegated = true;
            }
            catch (error) {
                // A synchronous claim already owns the result, even if a later callback threw.
                delegated = !unlink();
                throw error;
            }
        };
        const copyNow = inner.type === 'command-submit' && address.child && side.pane?.callbacks && !side.pending
            && !inner.images?.length && !inner.files?.length && parseCommand(inner.line)?.name === 'copy';
        const prefix = side.handle ? [] : parent.session.snapshotEvents();
        const admit = async () => {
            if (this.sides.get(parent) !== side) {
                finish?.({ acceptance: 'not-accepted' });
                return;
            }
            const settleLocal = (result) => {
                if (!operation || !finish?.({ acceptance: result.accepted ? 'accepted' : 'not-accepted' }))
                    return;
                const instance = side.pane?.deliveredWindow?.instance;
                side.lastLocalReceipt = { ...operation, ...result, ...(instance ? { instance } : {}) };
                if (this.sides.get(parent) === side)
                    this.push(parent, 'side_receipt', side.lastLocalReceipt);
            };
            const current = () => !cancelled && this.window(parent) === window && this.sides.get(parent) === side
                && (!bound || (!!side.pane && currentLiveEntryOf(side.pane) === bound));
            try {
                if (!current())
                    throw new Error(t('submit.expired'));
                if (copyNow)
                    return forward({ ...inner, sessionId: address.child });
                await this.restore(parent, side);
                if (!current())
                    throw new Error(t('submit.expired'));
                if (inner.type === 'shell-execute')
                    throw new Error(t('side.main_command', { name: 'shell' }));
                if (!side.handle && inner.type === 'command-submit') {
                    const registry = parent.ctx?.get('commands') ?? this.ctx.get('commands');
                    const bridge = currentLiveEntryOf(this.state)?.commandBridge;
                    if (!registry || !bridge)
                        throw new Error(t('side.unavailable'));
                    const command = bridge.sideOperation(registry, parent, inner.line);
                    if (command !== undefined) {
                        if (inner.files?.length || inner.images?.length)
                            throw new Error(t('side.operation_attachments'));
                        this.command(parent, command, true, inner.line);
                        settleLocal({ accepted: true, receiptKind: 'submission-receipt' });
                        return;
                    }
                    const reason = await bridge.firstSideCommandError(registry, parent, inner.line);
                    if (reason)
                        throw new Error(reason);
                }
                const child = await this.preparePane(parent, side, prefix, current);
                if (submits)
                    inner.sessionId = child.id;
                forward(inner);
            }
            catch (error) {
                const reason = cancelled ? t('submit.preparation_cancelled') : error instanceof Error ? error.message : String(error);
                if (operation && delegated)
                    return;
                if (operation)
                    settleLocal({ accepted: false, reason, receiptKind });
                else if (current())
                    this.push(parent, 'side_notice', { message: reason });
            }
        };
        // A bound /copy N must reserve its write before later root actions.
        if (copyNow)
            void admit();
        else
            side.lane = side.lane.then(admit);
    }
    refreshSharedSettings(source) {
        for (const pane of [this.state, ...Array.from(this.sides.values(), side => side.pane)]) {
            if (!pane || pane === source || pane.disposed)
                continue;
            const entry = currentLiveEntryOf(pane);
            const store = entry?.configStore;
            if (!store || settingsWritePending(store))
                continue;
            try {
                if (store.adoptLatest())
                    entry.recomputeConfigs?.();
            }
            catch (error) {
                this.logger.warn(`[dsh-build-tui] shared settings refresh: ${String(error)}`);
            }
        }
    }
    async stopForExit(cause, handles) {
        const failures = [];
        const attempt = async (work) => {
            try {
                await work();
            }
            catch (error) {
                failures.push(error);
            }
        };
        await Promise.all([...this.sides.values()].map(async (side) => {
            await attempt(() => side.draftQuery?.abort());
            await attempt(() => side.lane);
            const { pane, handle } = side;
            if (handle)
                handles.add(handle);
            if (pane) {
                pane.inputStopped = true;
                await attempt(() => stopInlineShells(pane));
                await attempt(() => currentLiveEntryOf(pane)?.submitLane.whenIdle());
                await attempt(() => failures.push(...disposeChatBindings(pane)));
                pane.disposed = true;
            }
            if (!handle)
                return;
            // Keep the live session in the host store for the common flush/read-back barrier.
            await attempt(() => handle.agent.cancel(cause));
            await attempt(() => handle.agent.whenIdle());
        }));
        this.sides.clear();
        if (failures.length)
            throw new AggregateError(failures, 'Side cleanup failed');
    }
}
//# sourceMappingURL=side-chat.js.map