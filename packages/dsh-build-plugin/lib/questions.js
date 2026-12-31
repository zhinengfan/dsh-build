import { TOOL_OUTCOME_UNKNOWN } from '@deepseek-ai/dsh-session';
import { UserQuestionError, } from '@deepseek-ai/dsh-user-questions';
import { isDeepStrictEqual } from 'node:util';
import { currentProjection } from './runtime/projection-read.js';
import { bindRequest, matchesRequest, requestControl } from './runtime/window-control.js';
export function questionToDto(item) {
    const dto = { id: item.id, question: item.question };
    if (item.detail !== undefined)
        dto.detail = item.detail;
    if (item.header !== undefined)
        dto.header = item.header;
    if (item.multiSelect === true)
        dto.multiSelect = true;
    if (item.intent?.kind === 'plan-review') {
        const { kind, approve, callId } = item.intent;
        dto.intent = { kind, approve, ...(callId === undefined ? {} : { callId }) };
    }
    else if (item.intent?.kind === 'approval') {
        const { kind, approve, reject, remember } = item.intent;
        dto.intent = { kind, approve, reject, ...(remember ? { remember: { ...remember } } : {}) };
    }
    if (item.options?.length) {
        dto.options = item.options.map(({ label, description }) => ({
            label, ...(description === undefined ? {} : { description }),
        }));
    }
    return dto;
}
function planReviewOf(items) {
    const [item] = items;
    if (items.length !== 1 || item?.intent?.kind !== 'plan-review'
        || item.detail === undefined || item.multiSelect === true)
        return undefined;
    const options = item.options ?? [];
    const approve = item.intent.approve;
    if (options.length > 2 || !options.some(option => option.label === approve))
        return undefined;
    return { id: item.id, approve, decline: options.find(option => option.label !== approve)?.label, callId: item.intent.callId };
}
function validBatch(items, answers) {
    if (!Array.isArray(answers) || answers.length !== items.length)
        return false;
    const byId = new Map(items.map(item => [item.id, item]));
    return answers.every(answer => {
        const item = byId.get(answer?.id);
        if (!item)
            return false;
        byId.delete(item.id);
        const { selected, custom } = answer;
        if (!Array.isArray(selected) || new Set(selected).size !== selected.length
            || selected.some(label => !item.options?.some(option => option.label === label))
            || (custom !== undefined && (typeof custom !== 'string' || !custom.trim())))
            return false;
        if (item.intent?.kind === 'approval')
            return custom === undefined && selected.length === 1;
        return item.multiSelect === true || selected.length + Number(custom !== undefined) <= 1;
    });
}
function replyFor(message, callId) {
    const source = message.source;
    return source?.kind === 'user-question-reply' && source.outcome === 'answered'
        && source.callId === callId && !!message.id;
}
/** A foreground answer belongs to a waterfall. A late answer belongs only
 * to a current continued record on the same agent, even after a rebind. */
export class QuestionBridge {
    owner;
    agent;
    push;
    live = new Map();
    projected = new Map();
    constructor(owner, agent, push) {
        this.owner = owner;
        this.agent = agent;
        this.push = push;
    }
    install() {
        const { ctx } = this.agent;
        const listeners = [
            ctx.on('user-questions/request', (request, next) => {
                if (request.agent !== this.agent || this.agent.session.id !== this.owner.sessionId)
                    return next();
                return this.ask(request);
            }),
            ctx.on('agent/inbox/inserted', ({ agent, message }) => this.observe(agent, message, 'queued')),
            ctx.on('agent/inbox/claimed', ({ agent, message }) => this.observe(agent, message, 'claimed')),
            ctx.on('agent/inbox/discarded', ({ agent, message }) => this.observe(agent, message, 'discarded')),
            ctx.on('agent/status', ({ agent }) => {
                if (agent === this.agent && this.projected.size)
                    this.refresh();
            }),
        ];
        return () => {
            for (const dispose of listeners)
                dispose();
            this.clear();
        };
    }
    ask(request) {
        const { questions, wait, timeout, signal } = request;
        const review = planReviewOf(questions);
        const binding = bindRequest(this.owner, review ? 'plan-review' : 'question', review?.callId ?? wait?.callId);
        const event = requestControl('question', binding, {
            phase: wait?.timed ? 'timed' : 'blocking',
            questions: questions.map(questionToDto),
        });
        return new Promise((resolve, reject) => {
            const observer = new AbortController();
            const finish = (outcome, answer, error) => {
                if (!this.live.delete(binding.requestId))
                    return;
                signal?.removeEventListener('abort', withdraw);
                observer.abort();
                if (answer)
                    resolve(answer);
                else
                    reject(error ?? new UserQuestionError('question withdrawn', 'ASK_ABORTED'));
                if (outcome === 'timeout' && wait?.timed) {
                    // The old callback is gone. Hand only its draft to a fresh, read-only
                    // identity until the projection authorizes a late answer.
                    const next = bindRequest(this.owner, 'question', wait.callId);
                    this.projected.set(wait.callId, {
                        binding: next, record: { callId: wait.callId, questions, state: 'open' },
                        phase: 'open', mayWake: false,
                    });
                    this.push(requestControl('question_settled', binding, { outcome, nextRequestId: next.requestId }));
                }
                else {
                    this.push(requestControl(review ? 'plan_review_settled' : 'question_settled', binding, { outcome }));
                }
            };
            const withdraw = () => {
                const expired = signal?.reason?.code === 'ASK_TIMED_OUT';
                finish(expired ? (wait?.timed ? 'timeout' : 'expired') : 'interrupted', undefined, signal?.reason);
            };
            const pending = { binding, questions, review, timed: !!wait?.timed, event, finish };
            this.live.set(binding.requestId, pending);
            if (signal?.aborted)
                return withdraw();
            signal?.addEventListener('abort', withdraw, { once: true });
            if (review) {
                for (const other of this.live.values()) {
                    if (other !== pending && other.review)
                        other.finish('replaced');
                }
            }
            if (wait)
                this.removeProjected(wait.callId);
            try {
                this.push(event);
            }
            catch (error) {
                finish('interrupted', undefined, error);
                return;
            }
            if (timeout)
                void this.watchTimeout(pending, timeout.id, observer.signal);
        });
    }
    async watchTimeout(pending, id, signal) {
        // watchTimeout observes the host deadline. Neither holdTimeout nor
        // attachWait is a passive observer: both would change expiry.
        try {
            const clock = this.agent.ctx.get('userQuestions')?.watchTimeout(this.agent, id, signal);
            if (!clock)
                return;
            for await (const frame of clock) {
                if (signal.aborted || !this.live.has(pending.binding.requestId))
                    return;
                pending.event = requestControl('question', pending.binding, {
                    questions: pending.questions.map(questionToDto), phase: pending.timed ? 'timed' : 'blocking',
                    ...('remainingMs' in frame ? { expiresAt: Date.now() + frame.remainingMs } : { held: true }),
                });
                this.push(pending.event);
            }
        }
        catch {
            // The waterfall signal still owns expiry if its read-only clock goes away.
        }
    }
    respond(action) {
        const pending = this.live.get(action.requestId);
        if (!pending)
            return action.type === 'question-answer' && this.answerContinued(action);
        if (!matchesRequest(pending.binding, action))
            return false;
        if (action.type === 'question-answer') {
            if (!validBatch(pending.questions, action.answers))
                return false;
            pending.finish('answered', { answers: action.answers });
            return true;
        }
        const review = pending.review;
        if (!review)
            return false;
        switch (action.value) {
            case 'approve':
                pending.finish('approved', { answers: [{ id: review.id, selected: [review.approve] }] });
                return true;
            case 'continue':
                if (!review.decline || !action.text?.trim())
                    return false;
                pending.finish('feedback', {
                    answers: [{ id: review.id, selected: [review.decline], custom: action.text }],
                });
                return true;
            case 'close':
                pending.finish('closed', undefined, new UserQuestionError('the user closed plan review', 'ASK_CANCELLED'));
                return true;
            default:
                return false;
        }
    }
    onEvent(event) {
        if (!event.data)
            return;
        if (event.type === 'tool/call' && event.data.name === 'ask_user_question') {
            this.removeProjected(event.data.callId);
            this.refresh();
        }
        else if ((event.type === 'tool/result' && (this.projected.has(event.data.message.toolCallId)
            || this.live.size || event.data.error?.code === TOOL_OUTCOME_UNKNOWN))
            || event.type === 'tool/ptc-dispatch'
            || (event.type === 'user/message' && event.data.source?.kind === 'user-question-reply')
            || (this.projected.size && event.type === 'turn/end'))
            this.refresh();
    }
    readActive() {
        try {
            const { ctx, session } = this.agent;
            if (!ctx.get('userQuestions'))
                return;
            const cut = ctx.get('sessionProjections')?.getProjections(session, ['userQuestions']);
            if (!cut || cut.asOfSeq !== session.seq - 1)
                return;
            return currentProjection(cut, 'userQuestions')?.active;
        }
        catch {
            return;
        }
    }
    observe(agent, message, state) {
        if (agent !== this.agent || message.source?.kind !== 'user-question-reply')
            return;
        const callId = message.source.callId;
        const entry = this.projected.get(callId);
        if (!entry || !replyFor(message, callId))
            return;
        if (state === 'discarded') {
            // An unseen discard cannot release an anonymous REPLY_QUEUED lock.
            if (entry.reply?.messageId !== message.id)
                return;
            entry.reply = undefined;
        }
        else {
            if (entry.reply?.messageId && entry.reply.messageId !== message.id)
                return;
            entry.reply = { messageId: message.id, claimed: state === 'claimed' || entry.reply?.claimed };
        }
        this.refresh();
    }
    removeProjected(callId) {
        const entry = this.projected.get(callId);
        if (!entry)
            return;
        this.projected.delete(callId);
        this.push(requestControl('question_settled', entry.binding, { outcome: 'removed' }));
    }
    publish(entry) {
        this.push(requestControl('question', entry.binding, {
            questions: entry.record.questions.map(questionToDto), phase: entry.phase, mayWake: entry.mayWake,
        }));
    }
    refresh(rebind = false) {
        const active = this.readActive();
        if (!active) {
            for (const entry of this.projected.values()) {
                if (entry.phase !== 'continued')
                    continue;
                entry.phase = 'open';
                entry.binding.revision++;
                if (!rebind)
                    this.publish(entry);
            }
            return;
        }
        const records = new Map(active.map(record => [record.callId, record]));
        for (const live of this.live.values()) {
            if (!live.binding.callId)
                continue;
            const record = records.get(live.binding.callId);
            if (!live.review && live.timed && record?.state === 'continued') {
                live.finish('timeout', undefined, new UserQuestionError('foreground wait ended', 'ASK_TIMED_OUT'));
            }
            else if (record)
                records.delete(record.callId);
        }
        for (const [callId, entry] of this.projected) {
            const next = records.get(callId);
            if (!next || !isDeepStrictEqual(next.questions, entry.record.questions))
                this.removeProjected(callId);
        }
        const { inbox, status } = this.agent;
        const queued = new Map();
        for (const message of [...(inbox?.nextStep ?? []), ...(inbox?.nextTurn ?? [])]) {
            if (message.source?.kind !== 'user-question-reply')
                continue;
            const id = message.source.callId;
            if (records.has(id) && replyFor(message, id))
                queued.set(id, queued.has(id) ? null : message);
        }
        for (const [callId, record] of records) {
            const previous = this.projected.get(callId);
            const entry = previous ?? {
                record, binding: bindRequest(this.owner, 'question', callId), phase: 'open', mayWake: false,
            };
            const reply = queued.get(callId);
            if (reply !== undefined && !entry.reply?.messageId)
                entry.reply = reply ? { messageId: reply.id } : {};
            const phase = entry.reply
                ? entry.reply.uncertain ? 'unknown' : entry.reply.claimed ? 'claimed' : 'queued'
                : record.state;
            const mayWake = phase === 'continued' && status !== 'running';
            if (previous && previous.phase === phase && previous.mayWake === mayWake && !rebind)
                continue;
            if (previous && (previous.phase !== phase || previous.mayWake !== mayWake))
                entry.binding.revision++;
            Object.assign(entry, { phase, mayWake, record });
            this.projected.set(callId, entry);
            this.publish(entry);
        }
    }
    answerContinued(action) {
        const call = action.approvalKey;
        if (!call || !this.projected.has(call))
            return false;
        this.refresh();
        const entry = this.projected.get(call);
        if (!entry || entry.reply || entry.phase !== 'continued' || !matchesRequest(entry.binding, action)
            || !validBatch(entry.record.questions, action.answers))
            return false;
        const service = this.agent.ctx.get('userQuestions');
        if (!service)
            return false;
        const { callId } = entry.record;
        // steer() can synchronously emit inserted, claimed, discarded, or even
        // admission. Reserve the request before entering host code.
        const reservation = {};
        entry.reply = reservation;
        try {
            if (!service.answer(this.agent, callId, { answers: action.answers })) {
                this.removeProjected(callId);
                return false;
            }
        }
        catch (error) {
            if (entry.reply === reservation && !(error instanceof UserQuestionError && error.code === 'REPLY_QUEUED')) {
                entry.reply = { uncertain: true };
            }
        }
        this.refresh();
        return true;
    }
    pendingCount() {
        return this.pendingRequestIds().length;
    }
    pendingRequestIds() {
        return [...this.live.keys(), ...[...this.projected.values()]
                .filter(item => item.phase === 'continued').map(item => item.binding.requestId)];
    }
    repushPending() {
        this.refresh(true);
        for (const { event } of this.live.values())
            this.push(event);
        return this.live.size + this.projected.size;
    }
    clear() {
        for (const question of this.live.values())
            question.finish('interrupted');
        this.projected.clear();
    }
}
//# sourceMappingURL=questions.js.map