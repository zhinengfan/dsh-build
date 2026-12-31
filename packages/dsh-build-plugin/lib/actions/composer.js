import { textFromContentBlocks } from '../projection.js';
import { changePreview } from '../runtime/turn-changes.js';
import { deliveryAllowed, deliveryToken, retainInputDuringSwitch } from '../runtime/session-transition.js';
import { buildPermissionPresetsEvent, requestFileReferences, resolveCapability } from '../pickers.js';
import { copyTextAndReport, pushCommandResult } from '../lifecycle.js';
import { pushQueueSnapshot, submitTextViaLane } from '../runtime/queue-actions.js';
import { checkSubmission, claimSubmission, deliverSubmission, observeSubmissionAcceptance, ownsSubmission } from '../runtime/submission-receipt.js';
import { SIDE_OPERATIONS } from '../commands/catalog.js';
import { pushControlNew } from '../runtime/window-control.js';
import { createUserMessage } from '@deepseek-ai/dsh-llm';
import { admitEncodedImages } from '@deepseek-ai/dsh-attachment';
import { stripSubmittedImageAnchors, submitWithImages, } from '../attachments.js';
import { beginCommandFiles, commandImage, saveSelectedFile, trackCommandAdmission, withCommandSubmission, } from '../runtime/command-attachments.js';
import { RESYNC_CONTROL_SEQ, isEligibleActivityEvent } from '../types.js';
import { currentLiveEntryOf } from '../runtime/state.js';
import { t } from '../i18n.js';
/**
 * One ordinary user-message submission funnel (text or images). The `submit`
 * action and the host-resolved native head-skill branch share this exact
 * path so the serialized SubmitLane, image admission,
 * capability gating, queue projection and accepted/rejected receipts cannot
 * diverge.
 */
export function submitOrdinaryUserMessage(ctx, state, logger, agent, text, images, actionSubmissionId, scope, files = [], source, admitted = agent ? currentLiveEntryOf(state)?.submitLane.stamp(agent) : undefined, receipt = event => pushControlNew(source?.state ?? state, event)) {
    // A switch can freeze input after Rust has handed off a draft. Reject
    // through its original receipt so only that pending copy can be restored.
    if (source && (!source.current() || state.disposed || state.inputStopped || !agent)) {
        emitComposerReceipt(receipt, actionSubmissionId, images.length + files.length > 0, 'not-accepted', t('submit.expired'));
        return;
    }
    if (state.disposed)
        return;
    if (state.inputStopped) {
        retainInputDuringSwitch(state, (images.length > 0 || files.length > 0)
            ? { kind: 'image', text, submissionId: actionSubmissionId }
            : { kind: 'text', text, submissionId: actionSubmissionId }, receipt);
        return;
    }
    const recipientEntry = currentLiveEntryOf(state);
    if (!recipientEntry || agent === null || recipientEntry.handle.agent !== agent || !admitted) {
        emitComposerReceipt(receipt, actionSubmissionId, images.length + files.length > 0, 'not-accepted', 'no active agent');
        return;
    }
    // Preserve the user's exact text. `trim()` is only a blank-input check;
    // leading/trailing whitespace is meaningful for code, prose and tests.
    const deliveryMode = scope === 'steer' ? 'steer' : 'queue';
    if (text.trim().length === 0 && images.length === 0 && files.length === 0) {
        emitComposerReceipt(receipt, actionSubmissionId, false, 'not-accepted');
        return;
    }
    // ALL user-message submits ride ONE serialized
    // lane. DSH queues followups in call order, so image admission latency
    // (detached promise) used to let a later text submit overtake an earlier
    // image prompt — and multiple image submits reordered by admission
    // completion. The lane also drops stale tasks (disposed session /
    // agent replaced) instead of firing at the wrong handle.
    const { submitLane, queueProjection: projection } = recipientEntry;
    const origin = state.deliveredWindow;
    const showQueue = () => { if (currentLiveEntryOf(state) === recipientEntry)
        pushQueueSnapshot(state); };
    const visible = () => currentLiveEntryOf(state) === recipientEntry && !state.disposed
        && (!source || currentLiveEntryOf(source.state)?.handle.agent === source.agent);
    const live = () => (source?.current() ?? true) && ownsSubmission(state, recipientEntry, agent, origin);
    const laneError = () => logger.error('[dsh-build-tui] attachment handoff failed');
    if (images.length > 0 || files.length > 0) {
        // Never invent an ID that cannot resolve the origin composer's draft.
        if (!actionSubmissionId)
            return;
        const submissionId = actionSubmissionId;
        const target = { recipient: recipientEntry.sessionId };
        projection.register(submissionId, deliveryMode === 'steer' ? 'steer' : 'image', text || '[image]');
        const preparing = new AbortController();
        const textOnly = scope === 'text-only';
        const rejectImage = (reason, restore = true, options = {}) => {
            const cancelled = preparing.signal.aborted;
            receipt({
                seq: RESYNC_CONTROL_SEQ,
                kind: 'image-submit-rejected',
                payload: {
                    submissionId,
                    ...target,
                    reason: cancelled ? t('queue.cancelled') : reason,
                    ...(restore && !cancelled ? {} : { restore: false }),
                    ...options,
                },
                control: true,
            });
        };
        // The official seam is typed against the full `AttachmentStore`; this
        // module duck-types the store/ref faces for testability (same pattern
        // as the fork seam's ForkSourceSessionLike cast).
        const admit = admitEncodedImages;
        let acceptance = 'not-accepted';
        submitLane.enqueue(live, async () => {
            const context = agent.ctx ?? ctx;
            const attachments = context.get('attachments');
            const useImages = images.length > 0 && !textOnly && typeof attachments?.saveImages === 'function';
            const route = useImages ? agent.model.current() : undefined;
            const modelIntent = recipientEntry.modelSelectionAppliedIntent;
            const current = () => live() && !preparing.signal.aborted;
            const sameModel = () => {
                if (!useImages)
                    return true;
                const selected = agent.model.current();
                return route && recipientEntry.modelSelectionAppliedIntent === modelIntent && selected?.provider === route.provider && selected.model === route.model;
            };
            if (useImages && !route)
                return rejectImage(t('image.no_model'));
            if (route) {
                const capability = await resolveCapability(context, route.provider, route.model);
                if (!current())
                    return rejectImage(t('submit.expired'));
                if (!sameModel())
                    return rejectImage(t('image.model_changed'));
                if (capability !== 'supported') {
                    const reason = t(capability === 'unknown' ? 'image.capability_unknown' : 'image.unsupported');
                    rejectImage(reason);
                    if (live() && visible())
                        pushCommandResult(state, t('image.not_sent', { reason }), 'warning');
                    return;
                }
            }
            if (files.length && (textOnly || (images.length && !useImages))) {
                return rejectImage(t('image.no_store'));
            }
            const fileBlocks = [];
            if (files.length > 0) {
                const { signal } = preparing;
                try {
                    for (const file of files)
                        fileBlocks.push({
                            type: 'file',
                            attachment: await saveSelectedFile(ctx, source?.agent ?? agent, file, signal, () => current() && !!sameModel()),
                        });
                }
                catch (error) {
                    const reason = error instanceof Error ? error.message : String(error);
                    rejectImage(reason);
                    if (source?.current() && visible())
                        pushCommandResult(state, reason, 'warning');
                    return;
                }
            }
            if (!current())
                return rejectImage(t('submit.expired'));
            if (!sameModel())
                return rejectImage(t('image.model_changed'));
            let refusal = t('submit.expired');
            const submit = (content, meta) => {
                // The store may have yielded across a cancellation or a model/session change.
                if (!current())
                    return false;
                if (!sameModel()) {
                    refusal = t('image.model_changed');
                    return false;
                }
                submitLane.handingOff(submissionId);
                const message = createUserMessage({
                    content: [...content, ...fileBlocks],
                    source: { kind: 'user' },
                    ...(meta === undefined ? {} : { meta }),
                });
                target.messageId = message.id;
                projection.forget(submissionId);
                projection.register(message.id, deliveryMode === 'steer' ? 'steer' : 'image', text || '[image]');
                const probe = observeSubmissionAcceptance(agent, message.id);
                try {
                    if (!deliverSubmission(recipientEntry, agent, admitted, deliveryMode, message)) {
                        projection.forget(message.id);
                        refusal = t('submit.steer_expired');
                        return false;
                    }
                    probe.accepted();
                    acceptance = probe.acceptance();
                }
                catch (error) {
                    acceptance = probe.acceptance(true);
                    throw error;
                }
                finally {
                    if (acceptance !== 'accepted')
                        projection.forget(message.id);
                    probe.dispose();
                }
                showQueue();
                return true;
            };
            if (images.length === 0) {
                const delivered = submit(text.trim() === '' ? [] : [{ type: 'text', text }]);
                emitComposerReceipt(receipt, submissionId, true, delivered ? 'accepted' : 'not-accepted', delivered ? undefined : refusal, { submitted: delivered, target });
                return;
            }
            const outcome = await submitWithImages({
                store: attachments,
                admit, submit, text, images, textOnly,
                notify: notice => { if (current() && visible())
                    pushCommandResult(source?.state ?? state, notice); },
                log: () => logger.info('[dsh-build-tui] image admission'),
            });
            if (outcome.kind === 'submitted' || outcome.kind === 'text-only') {
                receipt({
                    seq: RESYNC_CONTROL_SEQ,
                    kind: 'image-submit-accepted',
                    payload: { submissionId, ...target, submitted: true, ...(textOnly ? { retainedImages: true } : {}) },
                    control: true,
                });
            }
            else if (outcome.kind === 'unavailable') {
                rejectImage(outcome.reason, true, { canSendText: outcome.canSendText, notice: false });
            }
            else {
                rejectImage(outcome.kind === 'dropped' ? refusal : outcome.reason);
            }
        }, (error) => {
            if (preparing.signal.aborted)
                return rejectImage(t('queue.cancelled'), false);
            laneError();
            const reason = error instanceof Error ? error.message : String(error);
            emitComposerReceipt(receipt, submissionId, true, acceptance, reason, {
                restore: acceptance === 'not-accepted', submitted: acceptance === 'accepted', target,
                retainedImages: textOnly && acceptance === 'accepted',
            });
            if (live() && visible())
                pushCommandResult(state, reason, 'warning');
        }, () => {
            // A queued image dropped by the lane (fork/rewind freeze sets
            // `inputStopped` before `whenIdle`) must settle its Rust pending copy
            // with the same rejection receipt as any other image refusal. This
            // runs before the lane's tracking removal, so the source session
            // receives the receipt before its reset.
            const cancelled = live();
            rejectImage(t(source && cancelled ? 'queue.cancelled' : 'submit.expired'), !!source || !cancelled);
            projection.forget(submissionId);
            showQueue();
        }, {
            id: submissionId,
            hasImages: images.length > 0 && !textOnly,
            cancelPreparation: () => { preparing.abort(); return true; },
            onChange: showQueue,
            onSettled: () => {
                projection.forget(submissionId);
                showQueue();
            },
        });
        receipt.preparing?.(() => submitLane.cancel(submissionId));
        return;
    }
    submitTextViaLane(state, agent, logger, text, deliveryMode, actionSubmissionId, source, admitted, receipt);
}
/**
 * `/login` `/logout` 的第二个词永按 provider 名解析、
 * 可能是误粘的密钥（`DEEPSEEK_API_KEY` / `sk-…` 形态）——这两条命令的一切
 * 日志分支与冻结期草稿回装只允许出现命令名。返回规范命令名；其它命令返回
 * null（行为完全不变，回归面）。
 */
function secretBearingCommandName(line) {
    const name = line.trim().split(/\s+/)[0]?.toLowerCase() ?? '';
    return name === '/login' ? '/login' : name === '/logout' ? '/logout' : null;
}
function emitComposerReceipt(receipt, submissionId, attachments, acceptance, reason, { restore = true, submitted = false, retainedImages = false, target } = {}) {
    if (submissionId === undefined)
        return;
    const options = {
        ...(retainedImages ? { retainedImages } : {}),
        ...(reason === undefined ? {} : { reason }),
        ...(submitted ? { submitted } : {}),
        ...(restore && (attachments || acceptance === 'accepted') ? {} : { restore }),
    };
    receipt({
        seq: RESYNC_CONTROL_SEQ,
        kind: attachments ? (acceptance === 'accepted' ? 'image-submit-accepted' : 'image-submit-rejected') : 'submission-receipt',
        payload: { submissionId, ...target, ...(attachments && acceptance !== 'unknown' ? {} : { acceptance }), ...options },
        control: true,
    });
}
export function handleSubmitAction(ctx, state, logger, action, agent) {
    switch (action.type) {
        case 'submission-model':
            if (!agent || !state.sideChats?.openRecipientModel(agent, action)) {
                pushCommandResult(state, t('submit.expired'), 'warning');
            }
            break;
        case 'submission-cancel':
        case 'submission-check':
            checkSubmission(state, action);
            break;
        case 'submit': {
            const receipt = claimSubmission(state, action);
            if (!receipt)
                break;
            const attachments = (action.images?.length ?? 0) + (action.files?.length ?? 0) > 0;
            const cursor = action.submissionId ? currentLiveEntryOf(state)?.submissions.lookup(action.submissionId) : undefined;
            if (cursor?.side || (action.scope === 'text-only' && (!cursor?.result?.canSendText || !action.images?.length))) {
                emitComposerReceipt(receipt, action.submissionId, attachments, 'not-accepted', t('submit.expired'));
                break;
            }
            if (!state.inputStopped && (action.sessionId !== undefined || (action.files?.length ?? 0) > 0)
                && (agent === null || action.sessionId !== agent.session.id)) {
                emitComposerReceipt(receipt, action.submissionId, attachments, 'not-accepted', t('submit.expired'));
                break;
            }
            submitOrdinaryUserMessage(ctx, state, logger, agent, action.text, action.images ?? [], action.submissionId, action.scope, action.files, undefined, undefined, receipt);
            break;
        }
        default:
            return false;
    }
    return true;
}
function quoteOrigin(event, action) {
    if (!action.values || (event?.type !== 'user/message' && event?.type !== 'assistant/message'))
        return undefined;
    const { startByte, endByte } = action.values;
    if (!Number.isSafeInteger(startByte) || !Number.isSafeInteger(endByte) || startByte < 0 || startByte >= endByte
        || typeof action.text !== 'string' || /[\uD800-\uDFFF]/u.test(action.text))
        return undefined;
    if (!isEligibleActivityEvent(event))
        return undefined;
    const data = event.data;
    const message = 'message' in data ? data.message : data;
    if (!message || !('content' in message))
        return undefined;
    const content = message.content;
    if (event.type === 'user/message' && Array.isArray(content) && content.some(block => block.type !== 'text'))
        return undefined;
    const source = typeof content === 'string' ? content : textFromContentBlocks(content);
    if (!source)
        return undefined;
    const bytes = Buffer.from(source);
    if (endByte > bytes.length || endByte - startByte !== Buffer.byteLength(action.text))
        return undefined;
    const slice = bytes.subarray(startByte, endByte);
    if (slice.equals(Buffer.from(action.text)))
        return 'exact';
    if (source.includes('\r') && Buffer.from(source.replace(/\r\n?/gu, '\n'))
        .subarray(startByte, endByte).equals(Buffer.from(action.text)))
        return 'projected';
    const original = slice.toString();
    if (!Buffer.from(original).equals(slice))
        return undefined;
    return original.normalize() === action.text.normalize() ? 'projected' : undefined;
}
export async function handleSelectionQuote(root, agent, action) {
    const { requestId, view, sessionId, generation, childSessionId, fromSeq, sideWindow } = action;
    const native = root.native;
    const owner = () => sideWindow ? agent && root.sideChats?.quotePane(agent, sideWindow) : root;
    const pane = owner();
    const entry = pane && currentLiveEntryOf(pane);
    const valid = () => pane && entry && !pane.disposed && !pane.inputStopped && owner() === pane
        && currentLiveEntryOf(pane) === entry && entry.handle.agent.session.id === sessionId
        && pane.deliveredWindow?.sessionId === sessionId && pane.deliveredWindow.generation === generation;
    let event;
    if (typeof requestId === 'string' && requestId && typeof view === 'string' && view
        && Number.isSafeInteger(fromSeq) && fromSeq >= 0 && entry && valid()) {
        try {
            event = childSessionId != null
                ? await entry.workSurfaces?.memberQuoteEvent(childSessionId, fromSeq)
                : entry.handle.agent.session.snapshotEvents().find((item, index) => item.seq === fromSeq
                    && (!sideWindow || index >= (entry.handle.agent.session.inheritedEventCount ?? 0)));
        }
        catch {
            event = undefined;
        }
    }
    if (!native || root.native !== native || root.disposed || !root.tuiReady)
        return;
    const identity = { requestId: requestId ?? null, view: view ?? null, sessionId, generation: generation ?? null,
        fromSeq, ...(childSessionId != null && { childSessionId }) };
    const origin = valid() && quoteOrigin(event, action);
    const payload = origin
        ? { ...identity, ok: true, text: action.text, origin }
        : { ...identity, ok: false, reason: t('quote.invalid') };
    native.pushEvents([{ seq: RESYNC_CONTROL_SEQ, kind: 'composer_quote_result', control: true, payload }]);
}
export function handleComposerUtilityAction(ctx, state, logger, action, agent) {
    switch (action.type) {
        case 'change-preview': {
            if (!agent)
                break;
            const token = deliveryToken(state);
            void changePreview(agent.session, action, preview => {
                if (deliveryAllowed(state, token)) {
                    pushControlNew(state, {
                        seq: RESYNC_CONTROL_SEQ, kind: 'change_preview', control: true,
                        payload: { requestId: action.requestId, ...preview },
                    });
                }
            });
            break;
        }
        case 'file-reference-query': {
            requestFileReferences(ctx, state, logger, action.text, action.revision, action.sessionId, action.scope === 'diff-path' ? 'diff-path' : action.scope === 'path');
            break;
        }
        case 'copy': {
            copyTextAndReport(state, action);
            break;
        }
        default:
            return false;
    }
    return true;
}
export function handleCommandSubmissionAction(ctx, state, logger, action) {
    switch (action.type) {
        case 'command-submit': {
            if (state.disposed)
                return true;
            const receipt = claimSubmission(state, action);
            if (!receipt)
                return true;
            const secret = secretBearingCommandName(action.line);
            const images = action.images ?? [];
            const files = action.files ?? [];
            const carriesAttachments = images.length + files.length > 0;
            const settle = (acceptance, reason) => {
                emitComposerReceipt(receipt, action.submissionId, carriesAttachments, acceptance, reason, { restore: secret === null && acceptance !== 'unknown' });
            };
            if (state.inputStopped) {
                if (secret !== null) {
                    settle('not-accepted', t('submit.expired'));
                    retainInputDuringSwitch(state, { kind: 'text', text: secret });
                }
                else if (!carriesAttachments && action.submissionId !== undefined) {
                    settle('not-accepted', t('submit.expired'));
                }
                else {
                    retainInputDuringSwitch(state, carriesAttachments
                        ? { kind: 'image', text: action.line, submissionId: action.submissionId }
                        : { kind: 'text', text: action.line, ...(action.submissionId === undefined ? {} : { submissionId: action.submissionId }) }, receipt);
                }
                return true;
            }
            const entry = currentLiveEntryOf(state);
            const agent = entry?.handle.agent;
            const cursor = action.submissionId && entry ? entry.submissions.lookup(action.submissionId) : undefined;
            if (action.scope === 'text-only') {
                if (!cursor?.result?.canSendText || !images.length || files.length) {
                    settle('not-accepted', t('submit.expired'));
                    return true;
                }
                if (!cursor.side) {
                    // The first attempt classified this line as a message. A command
                    // registered since then must never intercept its text-only retry.
                    if (!entry || !agent || cursor.result.recipient !== entry.sessionId
                        || (action.sessionId !== undefined && action.sessionId !== entry.sessionId)) {
                        settle('not-accepted', t('submit.expired'));
                    }
                    else {
                        submitOrdinaryUserMessage(ctx, state, logger, agent, action.line, images, action.submissionId, 'text-only', files, undefined, undefined, receipt);
                    }
                    return true;
                }
            }
            const bridge = entry?.commandBridge;
            const scope = agent?.ctx ?? ctx;
            const commands = scope.get('commands');
            if (entry === null || agent === undefined || bridge == null || commands === undefined
                || (action.sessionId !== undefined && action.sessionId !== agent.session.id)
                || (files.length > 0 && (action.submissionId === undefined || action.sessionId === undefined))) {
                settle('not-accepted', t('submit.expired'));
                return true;
            }
            const token = deliveryToken(state);
            const admitted = entry.submitLane.stamp(agent);
            // The turn that an explicitly refused /steer addressed may have ended.
            // An operation-row retry joins the queue like other composer retries.
            const mode = (action.attempt ?? 1) === 1 && agent.status === 'running' ? 'steer' : 'queue';
            const submitSteer = (text) => submitTextViaLane(state, agent, logger, text, mode, action.submissionId, undefined, admitted, receipt);
            const session = agent.session;
            const live = () => deliveryAllowed(state, token) && entry.handle.agent === agent && agent.session === session;
            // Strip only owned image anchors before command parsing so a command
            // whose grammar takes no prose still sees its ordinary verb.
            const line = stripSubmittedImageAnchors(action.line, images);
            const sideChats = state.sideChats;
            const question = sideChats && bridge.sideOperation(commands, agent, action.line);
            const body = question && stripSubmittedImageAnchors(question, images).trim();
            if (sideChats && question && body && !SIDE_OPERATIONS.some(operation => operation === body)) {
                void sideChats.submitFromMain(agent, {
                    type: 'submit', text: question, images, files, submissionId: action.submissionId, attempt: action.attempt, scope: action.scope,
                }, receipt).catch(error => settle('not-accepted', error instanceof Error ? error.message : String(error)));
                return true;
            }
            if (cursor?.side || action.scope === 'text-only') {
                settle('not-accepted', t('submit.expired'));
                return true;
            }
            const keepPresetImages = images.length > 0 && files.length === 0 && state.presetAvailable
                && line.trim() === '/preset';
            const commandName = secret ?? /^\/[^\s]*/u.exec(line)?.[0] ?? '/';
            void (async () => {
                let batch;
                const admission = carriesAttachments ? trackCommandAdmission(entry) : undefined;
                if (admission)
                    receipt.preparing?.(admission.cancel);
                try {
                    const outcome = await withCommandSubmission(session, action.submissionId, () => bridge.execute({ commands, submitSteer }, agent, line, carriesAttachments && !keepPresetImages ? async (signal) => {
                        if (!live())
                            throw new Error(t('submit.expired'));
                        const model = images.length ? agent.model.current() : undefined;
                        const modelIntent = entry.modelSelectionAppliedIntent;
                        const sameModel = () => {
                            if (!model)
                                return true;
                            const selected = agent.model.current();
                            return modelIntent === entry.modelSelectionAppliedIntent && selected?.provider === model.provider && selected.model === model.model;
                        };
                        if (images.length > 0) {
                            const capability = model === undefined ? 'unknown' : await resolveCapability(scope, model.provider, model.model);
                            signal.throwIfAborted();
                            if (!live())
                                throw new Error(t('submit.expired'));
                            if (!sameModel())
                                throw new Error(t('image.model_changed'));
                            if (capability !== 'supported') {
                                throw new Error(t(capability === 'unknown' ? 'image.capability_unknown' : 'image.unsupported'));
                            }
                        }
                        if (files.length > 0 && action.submissionId !== undefined) {
                            batch = beginCommandFiles(ctx, session, action.submissionId, live);
                        }
                        const items = images.map((image, index) => ({
                            order: image.order ?? index, attachment: commandImage(image),
                        }));
                        for (const file of files) {
                            const ref = await saveSelectedFile(ctx, agent, file, signal, () => live() && sameModel());
                            if (batch !== undefined)
                                items.push({ order: file.order, attachment: batch.stage(ref) });
                        }
                        if (!live())
                            throw new Error(t('submit.expired'));
                        if (!sameModel())
                            throw new Error(t('image.model_changed'));
                        signal.throwIfAborted();
                        receipt.preparing?.();
                        return items.sort((a, b) => a.order - b.order).map(item => item.attachment);
                    } : undefined, admission?.signal), action.values);
                    // The FIFO owns the receipt, including draft recovery on a late stop.
                    if (outcome.kind === 'submitted')
                        return;
                    if (outcome.kind === 'executed') {
                        const rejected = outcome.outcome === 'error';
                        if (keepPresetImages && !rejected && action.submissionId !== undefined) {
                            receipt({
                                seq: RESYNC_CONTROL_SEQ,
                                kind: 'image-submit-rejected',
                                payload: { submissionId: action.submissionId, restoreText: false, notice: false },
                                control: true,
                            });
                        }
                        else {
                            settle(rejected ? 'not-accepted' : 'accepted', rejected ? outcome.text : undefined);
                        }
                        if (!live()) {
                            logger.warn(`[dsh-build-tui] command-submit dropped: generation no longer current (${commandName})`);
                            return;
                        }
                        if (commandName === 'plan' || commandName === '计划') {
                            void entry.snapshotBuilder?.refresh();
                        }
                        logger.info(`[dsh-build-tui] command executed: ${commandName}`);
                        // A silent-open command (a panel is the feedback) settles with no
                        // text: pushing it would paint a bare ✓ in the hint row and cover
                        // the surface's own notices. Only real text or a non-success face
                        // becomes a command_result.
                        if (outcome.text !== undefined
                            || outcome.outcome === 'error'
                            || outcome.outcome === 'warning') {
                            pushCommandResult(state, outcome.text ?? '', outcome.outcome);
                        }
                        if ((line.startsWith('/permission ') || line.startsWith('/权限 ')) && /\s+\S/u.test(line)) {
                            const presets = buildPermissionPresetsEvent(ctx, state);
                            if (presets !== null)
                                pushControlNew(state, presets);
                        }
                        return;
                    }
                    if (!live()) {
                        logger.warn(`[dsh-build-tui] command-submit dropped: generation no longer current (${commandName})`);
                        settle('not-accepted', t('submit.expired'));
                        return;
                    }
                    if (outcome.kind === 'skill' || outcome.kind === 'not-a-command') {
                        submitOrdinaryUserMessage(ctx, state, logger, agent, action.line, images, action.submissionId, undefined, files, undefined, admitted, receipt);
                        return;
                    }
                    if (outcome.kind === 'skill-unavailable') {
                        const message = t('skill.unavailable');
                        settle('not-accepted', message);
                        pushCommandResult(state, message, 'warning');
                        return;
                    }
                    const message = t('command.unknown', { name: commandName });
                    settle('not-accepted', message);
                    pushCommandResult(state, message, 'error');
                    logger.warn(`[dsh-build-tui] unknown command: ${commandName}`);
                }
                catch {
                    // A thrown invocation may already have acted. Consume its pending
                    // copy, show uncertainty, and leave any further action to the user.
                    const message = t('submit.unknown');
                    settle('unknown', message);
                    if (live())
                        pushCommandResult(state, message, 'warning');
                    logger.warn(`[dsh-build-tui] command outcome unknown: ${commandName}`);
                }
                finally {
                    batch?.dispose();
                    admission?.dispose();
                }
            })();
            break;
        }
        default:
            return false;
    }
    return true;
}
//# sourceMappingURL=composer.js.map