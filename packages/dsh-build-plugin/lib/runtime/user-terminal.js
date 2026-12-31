import { randomUUID } from 'node:crypto';
import { ReadableStream } from 'node:stream/web';
import { CommandId } from '@deepseek-ai/dsh-commands';
import { TERMINAL_SUBMIT_COMMAND } from '../event-fold.js';
import { brandString } from '@deepseek-ai/dsh-brand';
import { diagnosticText } from './model-diagnostics.js';
import { t } from '../i18n.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
function reason(error) {
    return diagnosticText(error instanceof Error ? error.message : String(error));
}
function dimensions(limits, cols, rows) {
    return {
        cols: Math.min(limits.maxCols, Math.max(2, cols !== undefined && Number.isSafeInteger(cols) ? cols : 80)),
        rows: Math.min(limits.maxRows, Math.max(1, rows !== undefined && Number.isSafeInteger(rows) ? rows : 24)),
    };
}
function attach(ctx, attachment) {
    const { identity, terminal, stop } = attachment;
    const reader = new ReadableStream({
        start(controller) { attachment.uplink = controller; },
    }).getReader();
    const source = {
        [Symbol.asyncIterator]: () => ({
            next: async () => {
                const result = await reader.read();
                return result.done ? { done: true, value: undefined } : { done: false, value: result.value };
            },
            return: async () => {
                attachment.uplink = undefined;
                await reader.cancel();
                return { done: true, value: undefined };
            },
        }),
    };
    const invocation = {
        request: { namespace: 'terminal', method: 'attach', args: {} },
        service: 'terminalController',
        signal: stop.signal,
        peer: {
            id: brandString(identity.attachmentId), ctx, signal: stop.signal,
            principal: { kind: 'owner' }, interactions: 'none', dispose: async () => stop.abort(),
        },
        // RC.5's generic is selected by the receiving method. This local
        // invocation only calls attach, whose uplink is TerminalInput.
        uplink: () => source,
    };
    // The TUI context injects the controller. The Agent context supplies the
    // execution environment through the exact Agent passed to the controller.
    return ctx.extend({ invocation }).terminalController.attach(terminal.agent, terminal.id, stop.signal);
}
/** The window controls one attachment. The host retains its Session's process. */
export class UserTerminalBridge {
    ctx;
    push;
    isCurrent;
    lifetime = new AbortController();
    terminals = new Map();
    attachments = new Set();
    observedOwners = new WeakSet();
    view;
    controller;
    constructor(ctx, push, isCurrent) {
        this.ctx = ctx;
        this.push = push;
        this.isCurrent = isCurrent;
        this.controller = ctx.terminalController;
    }
    open(agent, action, receipt) {
        const sessionId = String(agent.id);
        if (this.lifetime.signal.aborted || !this.isCurrent(agent) || action.sessionId !== sessionId) {
            this.reject(receipt, action, action.sessionId ?? sessionId, t('terminal.session_changed'));
            return;
        }
        try {
            const limits = this.controller.environment(agent, this.lifetime.signal);
            const size = dimensions(limits, action.cols, action.rows);
            if (action.command !== '' && Buffer.byteLength(action.command + '\r') > limits.maxInputBytes) {
                throw new Error(t('terminal.input_limit'));
            }
            let terminal = this.terminals.get(agent.session);
            if (terminal?.closing !== undefined)
                throw new Error(t('terminal.closing'));
            if (terminal === undefined) {
                const id = brandString(randomUUID());
                terminal = {
                    agent, id, ready: this.controller.create(agent, { id, ...size }, this.lifetime.signal),
                    observe: new AbortController(),
                };
                this.terminals.set(agent.session, terminal);
                this.observeOwner(agent);
                void this.observeExit(terminal);
            }
            if (this.view !== undefined)
                this.hide(this.view);
            const attachment = {
                terminal, limits, identity: { sessionId, terminalId: terminal.id, attachmentId: randomUUID() },
                stop: new AbortController(), visible: true, writable: false,
                nextSequence: 1, unacknowledged: new Map(), bytes: 0, submit: { action, receipt },
            };
            this.view = attachment;
            this.attachments.add(attachment);
            attachment.run = this.follow(attachment, size);
        }
        catch (error) {
            this.reject(receipt, action, sessionId, reason(error));
        }
    }
    act(agent, action) {
        const view = this.view;
        if (view === undefined
            || view.identity.sessionId !== action.sessionId
            || view.identity.terminalId !== action.terminalId
            || view.identity.attachmentId !== action.attachmentId)
            return;
        if (action.type === 'user-terminal-detach') {
            this.hide(view);
            return;
        }
        if (view.terminal.agent !== agent || !this.shown(view) || !view.writable)
            return;
        if (action.type === 'user-terminal-input') {
            if (typeof action.data === 'string' && action.data.length > 0)
                this.send(view, { type: 'write', data: action.data });
            return;
        }
        this.send(view, { type: 'resize', ...dimensions(view.limits, action.cols, action.rows) });
    }
    /** Unbind the exact window without interrupting its process or a sent command's receipt. */
    hideFor(agent) {
        if (this.view?.terminal.agent === agent)
            this.hide(this.view);
    }
    async close(agent) {
        const terminal = this.terminals.get(agent.session);
        if (terminal === undefined || terminal.agent !== agent)
            return false;
        terminal.closing ??= this.controller.close(agent, terminal.id).then(() => {
            this.release(terminal);
        }).catch((error) => {
            delete terminal.closing;
            throw error;
        });
        await terminal.closing;
        return true;
    }
    owns(info, session) {
        const terminal = this.terminals.get(session);
        return terminal?.id === info.id && terminal.closing === undefined && info.origin === 'user' && info.control === 'user';
    }
    async dispose() {
        this.lifetime.abort();
        for (const attachment of this.attachments)
            attachment.stop.abort();
        const results = await Promise.allSettled([
            ...[...this.attachments].map(attachment => attachment.run),
            ...[...this.terminals.values()].map(terminal => this.close(terminal.agent)),
        ]);
        const failures = results.flatMap(result => result.status === 'rejected' ? [result.reason] : []);
        if (failures.length > 0)
            throw new AggregateError(failures, failures.map(reason).join(', '));
    }
    activeSessionIds() {
        return [...this.terminals.keys()].map(session => String(session.id));
    }
    observeOwner(agent) {
        if (this.observedOwners.has(agent))
            return;
        this.observedOwners.add(agent);
        agent.ctx.effect(() => () => {
            const terminal = this.terminals.get(agent.session);
            if (terminal?.agent === agent)
                this.release(terminal);
            for (const attachment of this.attachments) {
                if (attachment.terminal.agent === agent)
                    attachment.stop.abort();
            }
        }, 'dsh-build.user-terminal');
    }
    release(terminal, exitCode) {
        const { agent, id } = terminal;
        if (this.terminals.get(agent.session) !== terminal)
            return false;
        this.terminals.delete(agent.session);
        terminal.observe.abort();
        const sessionId = String(agent.id);
        this.emit('user_terminal_state', { sessionId, terminalId: id, state: 'exited', writable: false, exitCode: exitCode ?? null }, sessionId);
        return true;
    }
    async observeExit(terminal) {
        const { agent, id, observe } = terminal;
        try {
            await terminal.ready;
            for await (const roster of this.controller.watch(agent.session.id, observe.signal)) {
                if (observe.signal.aborted)
                    return;
                const info = roster.find(item => item.id === id);
                if (info?.state === 'running')
                    continue;
                if (this.release(terminal, info?.exitCode) && info !== undefined)
                    await this.controller.close(agent, id);
                return;
            }
        }
        catch {
            // Attached consumers still receive the authoritative terminal state.
        }
    }
    shown(attachment) {
        return attachment.visible && this.view === attachment && this.isCurrent(attachment.terminal.agent);
    }
    hide(attachment) {
        attachment.visible = false;
        if (this.view === attachment)
            this.view = undefined;
        this.finishHidden(attachment);
    }
    finishHidden(attachment) {
        if (!attachment.visible && attachment.unacknowledged.size === 0)
            attachment.stop.abort();
    }
    emit(kind, payload, sessionId) {
        if (this.lifetime.signal.aborted)
            return;
        this.push({ seq: RESYNC_CONTROL_SEQ, kind, payload, control: true, sessionId });
    }
    reject(receipt, action, sessionId, message) {
        receipt({ seq: RESYNC_CONTROL_SEQ, kind: 'shell-submit-rejected', control: true, sessionId,
            payload: { submissionId: action.submissionId, sessionId, reason: message } });
    }
    settle(attachment, rejection) {
        const submit = attachment.submit;
        if (submit === undefined)
            return;
        attachment.submit = undefined;
        if (rejection === undefined && submit.action.command !== '') {
            this.recordTerminalInput(attachment.terminal.agent, submit.action.command);
        }
        submit.receipt({ seq: RESYNC_CONTROL_SEQ, control: true, sessionId: attachment.identity.sessionId,
            kind: rejection === undefined ? 'shell-submit-accepted' : 'shell-submit-rejected',
            payload: { ...attachment.identity, submissionId: submit.action.submissionId,
                ...(rejection === undefined ? {} : { reason: rejection }) },
        });
        this.finishHidden(attachment);
    }
    recordTerminalInput(agent, command) {
        // The terminal accepted the write. the command in its owning
        // session, including when the window switched during the write.
        // Command events do not add anything to the model's messages.
        const commandId = CommandId(randomUUID());
        try {
            agent.session.append('command/run', {
                commandId, name: TERMINAL_SUBMIT_COMMAND, args: command, source: { kind: 'user' },
            });
            agent.session.append('command/done', { commandId, kind: 'success' });
        }
        catch (error) {
            this.ctx.logger.warn('Could not record the accepted Shell input in the Session Log', reason(error));
            // The write already took effect. A history failure cannot reject or
            // re-stage the command.
            this.emit('command_result', { text: t('terminal.history_failed'), outcome: 'warning' }, String(agent.id));
        }
    }
    send(attachment, input) {
        const uplink = attachment.uplink;
        if (!attachment.writable || uplink === undefined || attachment.stop.signal.aborted)
            return undefined;
        const sequence = attachment.nextSequence;
        const frame = input.type === 'write'
            ? { ...input, typed: true, sequence }
            : { ...input, sequence };
        const bytes = Buffer.byteLength(JSON.stringify(frame));
        if ((input.type === 'write' && Buffer.byteLength(input.data) > attachment.limits.maxInputBytes)
            || attachment.bytes + bytes > attachment.limits.maxBufferedBytes) {
            this.state(attachment, t('terminal.input_limit'));
            return undefined;
        }
        uplink.enqueue(frame);
        attachment.nextSequence++;
        attachment.unacknowledged.set(sequence, bytes);
        attachment.bytes += bytes;
        return sequence;
    }
    state(attachment, message) {
        const { identity, info, writable } = attachment;
        if (info === undefined || !this.shown(attachment))
            return;
        const detail = message ?? info.error;
        this.emit('user_terminal_state', {
            ...identity, state: info.state === 'running' ? 'running' : 'exited', writable,
            exitCode: info.exitCode,
            ...(detail === undefined ? {} : { message: diagnosticText(detail) }),
        }, identity.sessionId);
    }
    async follow(attachment, size) {
        const { identity, terminal, stop } = attachment;
        let created = false;
        try {
            await terminal.ready;
            created = true;
            if (!this.shown(attachment) || stop.signal.aborted)
                return;
            for await (const frame of attach(this.ctx, attachment)) {
                if (stop.signal.aborted)
                    break;
                switch (frame.type) {
                    case 'snapshot': {
                        if (!this.shown(attachment) || frame.info.id !== identity.terminalId)
                            return;
                        const submit = attachment.submit;
                        attachment.info = frame.info;
                        attachment.writable = frame.writable;
                        this.emit('user_terminal_snapshot', {
                            ...identity, screen: frame.screen, state: frame.info.state === 'running' ? 'running' : 'exited',
                            writable: frame.writable, cols: frame.info.cols, rows: frame.info.rows,
                            ...(submit === undefined ? {} : { submissionId: submit.action.submissionId }),
                        }, identity.sessionId);
                        if (frame.info.state !== 'running') {
                            if (this.release(terminal, frame.info.exitCode))
                                await this.controller.close(terminal.agent, terminal.id);
                            this.settle(attachment, t('terminal.read_only'));
                            return;
                        }
                        if (frame.writable && (frame.info.cols !== size.cols || frame.info.rows !== size.rows)) {
                            this.send(attachment, { type: 'resize', ...size });
                        }
                        if (submit === undefined)
                            break;
                        if (submit.action.command === '') {
                            this.settle(attachment);
                            break;
                        }
                        submit.sequence = this.send(attachment, { type: 'write', data: submit.action.command + '\r' });
                        if (submit.sequence === undefined) {
                            this.settle(attachment, t(frame.writable ? 'terminal.input_limit' : 'terminal.read_only'));
                        }
                        break;
                    }
                    case 'output':
                        if (this.shown(attachment)) {
                            this.emit('user_terminal_output', { ...identity, data: frame.data }, identity.sessionId);
                        }
                        break;
                    case 'state':
                        if (frame.info.id !== identity.terminalId)
                            return;
                        attachment.info = frame.info;
                        attachment.writable = frame.writable;
                        if (frame.info.state !== 'running') {
                            if (this.release(terminal, frame.info.exitCode))
                                await this.controller.close(terminal.agent, terminal.id);
                        }
                        else {
                            this.state(attachment);
                        }
                        break;
                    case 'ack': {
                        const bytes = attachment.unacknowledged.get(frame.sequence);
                        if (bytes === undefined)
                            break;
                        attachment.unacknowledged.delete(frame.sequence);
                        attachment.bytes -= bytes;
                        if (frame.sequence === attachment.submit?.sequence) {
                            this.settle(attachment, frame.refusal === undefined ? undefined : t('terminal.read_only'));
                        }
                        else if (frame.refusal !== undefined) {
                            this.state(attachment, t('terminal.read_only'));
                        }
                        this.finishHidden(attachment);
                        break;
                    }
                }
            }
        }
        catch (error) {
            if (!created)
                this.release(terminal);
            if (!stop.signal.aborted) {
                attachment.writable = false;
                const message = t('terminal.failed', { error: reason(error) });
                this.state(attachment, message);
                this.settle(attachment, attachment.submit?.sequence === undefined
                    ? message : t('terminal.delivery_unknown', { error: message }));
            }
        }
        finally {
            this.settle(attachment, t(attachment.submit?.sequence === undefined
                ? 'terminal.session_changed' : 'terminal.delivery_unknown', { error: '' }));
            stop.abort();
            this.attachments.delete(attachment);
            if (this.view === attachment)
                this.view = undefined;
        }
    }
}
//# sourceMappingURL=user-terminal.js.map