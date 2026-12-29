import { textFromContentBlocks } from '../projection.js';
import { sessionDiffPreview } from '../runtime/diff-catalog.js';
import { changePreview } from '../runtime/turn-changes.js';
import { deliveryAllowed, deliveryToken, retainInputDuringSwitch } from '../runtime/session-transition.js';
import { buildPermissionPresetsEvent, requestFileReferences, resolveCapability } from '../pickers.js';
import { copyTextAndReport, pushCommandResult } from '../lifecycle.js';
import { projectionFor, pushQueueSnapshot, registerQueuedMessage, submitTextViaLane } from '../runtime/queue-actions.js';
import { deliverSubmission, observeSubmissionAcceptance } from '../runtime/submission-receipt.js';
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
 * action and 's host-resolved native head-skill branch share this exact
 * path so the serialized SubmitLane, image admission,
 * capability gating, queue projection and accepted/rejected receipts cannot
 * diverge.
 */
export function submitOrdinaryUserMessage(ctx, state, logger, agent, text, images, actionSubmissionId, scope, files = [], source, admitted = agent ? state.submitLane.stopEpoch(agent) : 0) {
    // `inputStopped` is NO LONGER a silent
    // drop — the 's blocker was exactly this return paired with
    // Rust's submit-time draft clear (text gone from UI, action gone from
    // TS). Now: visible feedback + `draft_restore` puts the text back.
    // disposed stays silent (no live surface to act on). Check the input
    // lock before the handle guard: the residual action can arrive after a
    // transition has detached the current handle, and its draft still
    // needs the associated restore/reject handshake.
    const receiptState = source?.state ?? state;
    if (source && (!source.current() || state.disposed || state.inputStopped || !agent)) {
        emitComposerReceipt(receiptState, actionSubmissionId, images.length + files.length > 0, 'not-accepted', t('submit.expired'), { deferUntilEmpty: true });
        return;
    }
    if (state.disposed)
        return;
    if (state.inputStopped) {
        retainInputDuringSwitch(state, (images.length > 0 || files.length > 0)
            ? { kind: 'image', text, submissionId: actionSubmissionId }
            : { kind: 'text', text, submissionId: actionSubmissionId });
        return;
    }
    if (agent === null) {
        if (actionSubmissionId !== undefined)
            pushControlNew(state, {
                seq: RESYNC_CONTROL_SEQ, kind: 'submission-receipt',
                payload: { submissionId: actionSubmissionId, acceptance: 'not-accepted', reason: 'no active agent' }, control: true,
            });
        return;
    }
    // Preserve the user's exact text. `trim()` is only a blank-input check;
    // leading/trailing whitespace is meaningful for code, prose and tests.
    const deliveryMode = scope === 'steer' && agent.status === 'running' ? 'steer' : 'queue';
    if (text.trim().length === 0 && images.length === 0 && files.length === 0)
        return;
    // ALL user-message submits ride ONE serialized
    // lane. DSH queues followups in call order, so image admission latency
    // (detached promise) used to let a later text submit overtake an earlier
    // image prompt — and multiple image submits reordered by admission
    // completion. The lane also drops stale tasks (disposed session /
    // agent replaced) instead of firing at the wrong handle.
    const sourceEntry = currentLiveEntryOf(state);
    const live = () => (source?.current() ?? true) && !state.disposed && !state.inputStopped && sourceEntry !== null
        && currentLiveEntryOf(state) === sourceEntry && sourceEntry.handle.agent === agent;
    // capture the generation + identity at admission time; the final
    // delivery guards below (before each followup) are the delivery layer
    // the live() admission gate cannot provide.
    const token = deliveryToken(state);
    const laneError = (error) => logger.error(`[dsh-build-tui] submit lane task failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}`);
    // a draft with image chips submits image content blocks + text
    // block together. The admission runs against the official DSH seam;
    // degradation (store not composed) and admission refusals are visible
    // `command_result`s (submitWithImages contract in src/attachments.ts).
    if (images.length > 0 || files.length > 0) {
        // 图片提交握手 id（Rust 侧按 submissionId 对齐 accepted/rejected
        // 控制事件）；未带时 host 侧生成。
        const submissionId = actionSubmissionId ?? `img-${Date.now()}-${Math.random().toString(36).slice(2)}`;
        projectionFor(state).register(submissionId, deliveryMode === 'steer' ? 'steer' : 'image', text || '[image]');
        // one emitter for every image refusal (capability, admission outcome,
        // and a lane drop that never runs the task) so the id/reason
        // receipt shape cannot diverge. `restore:false` mirrors the text lane's
        // explicit-cancel arm (discard, don't re-fill); a liveness drop keeps the
        // default restore so the source draft/chips come back. Degraded submits
        // use `restoreText:false` to bring back only the unsent chips, and
        // `notice:false` because the localized command_result is the single
        // user-facing explanation (the Rust notice would repeat an internal
        // reason in English).
        const rejectImage = (reason, restore = true, shape = {}) => {
            pushControlNew(receiptState, {
                seq: RESYNC_CONTROL_SEQ,
                kind: 'image-submit-rejected',
                payload: {
                    submissionId,
                    reason,
                    ...(restore ? {} : { restore: false }),
                    ...(shape.restoreText === false ? { restoreText: false } : {}),
                    ...(shape.notice === false ? { notice: false } : {}),
                    ...(shape.submitted ? { submitted: true } : {}),
                },
                control: true,
            });
        };
        const attachments = (agent.ctx ?? ctx).get('attachments');
        // The official seam is typed against the full `AttachmentStore`; this
        // module duck-types the store/ref faces for testability (same pattern
        // as the fork seam's ForkSourceSessionLike cast).
        const admit = admitEncodedImages;
        let acceptance = 'not-accepted';
        state.submitLane.enqueue(live, async () => {
            // 提交前能力预检 —— 无 current 选路 / 当前模型不支持（或
            // 无法确认）图片时都拒绝：unsupported 与 unknown 都保留
            // draft/chips 并明确说明（避免“Session Log 有图、模型实际没看到”
            // 仍显示成功）。只有 supported 才进入 admission。
            const cur = sourceEntry?.handle.agent.model.current();
            if (images.length > 0 && cur === undefined) {
                rejectImage('当前未选定模型，无法提交图片');
                return;
            }
            const capability = images.length === 0 || cur === undefined
                ? 'supported' : await resolveCapability(agent.ctx ?? ctx, cur.provider, cur.model);
            if (capability !== 'supported') {
                const reason = capability === 'unknown' ? t('image.capability_unknown') : t('image.unsupported');
                rejectImage(reason);
                pushCommandResult(state, t('image.not_sent', { reason }), 'warning');
                return;
            }
            const fileBlocks = [];
            if (files.length > 0) {
                const { signal } = new AbortController();
                try {
                    for (const file of files)
                        fileBlocks.push({
                            type: 'file',
                            attachment: await saveSelectedFile(ctx, source?.agent ?? agent, file, signal, live),
                        });
                }
                catch (error) {
                    const reason = error instanceof Error ? error.message : String(error);
                    rejectImage(reason);
                    if (source?.current())
                        pushCommandResult(state, reason, 'warning');
                    return;
                }
            }
            let refusal = t('submit.expired');
            const submit = (content, meta) => {
                // (teardown/admission race): admission is the one async
                // window between enqueue and followup — teardown may have run
                // cancel/whenIdle/flush meanwhile. Re-check liveness HERE,
                // immediately before `followup`, and decline (return false) so
                // no new turn starts against a dead session. The lane's slot
                // start check alone is not enough.
                if (!live())
                    return false;
                // generation delivery guard (final delivery boundary): the
                // lane's live() above is only the admission gate — a real
                // transition can have committed between admission and this
                // followup. Accept only when the captured generation is still
                // the active one and the identity still matches.
                if (!deliveryAllowed(state, token)) {
                    pushCommandResult(state, t('submit.expired'), 'warning');
                    return false;
                }
                const message = createUserMessage({
                    content: [...content, ...fileBlocks],
                    source: { kind: 'user' },
                    ...(meta === undefined ? {} : { meta }),
                });
                projectionFor(state).forget(submissionId);
                registerQueuedMessage(state, message, deliveryMode === 'steer' ? 'steer' : 'image', text || '[image]');
                const probe = observeSubmissionAcceptance(agent, message.id);
                try {
                    if (!deliverSubmission(state, agent, admitted, deliveryMode, message)) {
                        projectionFor(state).forget(message.id);
                        refusal = t('submit.steer_expired');
                        return false;
                    }
                    probe.accepted();
                }
                finally {
                    acceptance = probe.acceptance();
                    probe.dispose();
                }
                pushQueueSnapshot(state);
                return true;
            };
            if (images.length === 0) {
                const delivered = submit(text.trim() === '' ? [] : [{ type: 'text', text }]);
                emitComposerReceipt(receiptState, submissionId, true, delivered ? 'accepted' : 'not-accepted', delivered ? undefined : refusal, { submitted: delivered });
                return;
            }
            if ((fileBlocks.length > 0 || source || state.sideParent) && typeof attachments?.saveImages !== 'function') {
                rejectImage('Attachments are unavailable.');
                return;
            }
            await submitWithImages({
                store: attachments,
                admit,
                submit,
                text,
                images,
                notify: (notice) => pushCommandResult(state, notice),
                log: (line) => {
                    logger.info(`[dsh-build-tui] image submit: ${line}`);
                },
            }).then((outcome) => {
                if (outcome.kind === 'rejected') {
                    logger.warn(`[dsh-build-tui] image submit rejected: ${outcome.reason}`);
                }
                else if (outcome.kind === 'dropped') {
                    logger.warn(`[dsh-build-tui] image submit dropped: ${outcome.reason}`);
                }
                // 握手 ack —— 提交成功推 accepted，其余非 submitted
                // outcome（rejected/dropped/degraded）推 rejected（同一
                // submissionId，Rust 侧按 id 对齐）。
                // 降级不是纯粹的拒绝：store 缺席时文字可能已按批准语义发出，图片
                // 一定没有。文字已发送时只回填未发送的 chips（`restoreText:false`），
                // 绝不把已发送原文放回 composer（再次 Enter 会重复发送），也不丢
                // 掉用户还能处理的图片 chips；图片-only 降级没有发出内容，仍恢复
                // 整条草稿。两者都已由 attachments 侧推送本地化 command_result，
                // 因此抑制 Rust 的内部英文 reason notice，避免同一事实提示两遍。
                if (outcome.kind === 'submitted') {
                    pushControlNew(receiptState, {
                        seq: RESYNC_CONTROL_SEQ,
                        kind: 'image-submit-accepted',
                        payload: { submissionId, submitted: true },
                        control: true,
                    });
                }
                else if (outcome.kind === 'degraded') {
                    rejectImage(outcome.reason, true, {
                        ...(outcome.textSent ? { restoreText: false, submitted: true } : {}),
                        notice: false,
                    });
                }
                else {
                    rejectImage(outcome.kind === 'dropped' ? refusal : outcome.reason);
                }
            });
        }, (error) => {
            laneError(error);
            const reason = error instanceof Error ? error.message : String(error);
            emitComposerReceipt(receiptState, submissionId, true, acceptance, reason, {
                restore: acceptance === 'not-accepted', submitted: acceptance === 'accepted',
            });
            if (live())
                pushCommandResult(state, reason, 'warning');
        }, () => {
            // A queued image dropped by the lane (fork/rewind freeze sets
            // `inputStopped` before `whenIdle`) must settle its Rust pending copy
            // with the same rejection receipt as any other image refusal. This
            // runs before the lane's tracking removal, so the source session
            // receives the receipt before its reset.
            const cancelled = live();
            rejectImage(t(source && cancelled ? 'queue.cancelled' : 'submit.expired'), !!source || !cancelled);
            projectionFor(state).forget(submissionId);
            pushQueueSnapshot(state);
        }, {
            id: submissionId,
            onChange: () => pushQueueSnapshot(state),
            onSettled: () => {
                projectionFor(state).forget(submissionId);
                pushQueueSnapshot(state);
            },
        });
        return;
    }
    if (text.trim().length === 0)
        return;
    submitTextViaLane(state, agent, logger, text, deliveryMode, actionSubmissionId, source, admitted);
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
// Submission IDs come from one composer and are unique within its window.
const composerSubmissions = new WeakMap();
function claimComposerSubmission(state, id) {
    if (id === undefined)
        return true;
    let seen = composerSubmissions.get(state);
    if (seen === undefined) {
        seen = new Set();
        composerSubmissions.set(state, seen);
    }
    if (seen.has(id))
        return false;
    seen.add(id);
    return true;
}
function emitComposerReceipt(state, submissionId, attachments, acceptance, reason, { restore = true, submitted = false, deferUntilEmpty = false } = {}) {
    if (submissionId === undefined)
        return;
    const options = {
        ...(deferUntilEmpty ? { deferUntilEmpty } : {}),
        ...(reason === undefined ? {} : { reason }),
        ...(submitted ? { submitted } : {}),
        ...(restore && (attachments || acceptance === 'accepted') ? {} : { restore }),
    };
    pushControlNew(state, {
        seq: RESYNC_CONTROL_SEQ,
        kind: attachments ? (acceptance === 'accepted' ? 'image-submit-accepted' : 'image-submit-rejected') : 'submission-receipt',
        payload: { submissionId, ...(attachments ? {} : { acceptance }), ...options },
        control: true,
    });
}
export function handleSubmitAction(ctx, state, logger, action, agent) {
    switch (action.type) {
        case 'submit': {
            if (!claimComposerSubmission(state, action.submissionId))
                break;
            const attachments = (action.images?.length ?? 0) + (action.files?.length ?? 0) > 0;
            if (!state.inputStopped && (action.sessionId !== undefined || (action.files?.length ?? 0) > 0)
                && (agent === null || action.sessionId !== agent.session.id)) {
                emitComposerReceipt(state, action.submissionId, attachments, 'not-accepted', t('submit.expired'));
                break;
            }
            submitOrdinaryUserMessage(ctx, state, logger, agent, action.text, action.images ?? [], action.submissionId, action.scope, action.files);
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
            void changePreview(agent.session, action, lines => {
                if (deliveryAllowed(state, token)) {
                    pushControlNew(state, {
                        seq: RESYNC_CONTROL_SEQ, kind: 'change_preview', control: true,
                        payload: { requestId: action.requestId, lines },
                    });
                }
            }, (path, signal) => {
                const cwd = (agent.ctx ?? ctx).get('workingDirectory')?.get(agent.session) ?? process.cwd();
                return sessionDiffPreview(agent.session, cwd, path, 'auto', signal);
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
            if (state.disposed || !claimComposerSubmission(state, action.submissionId))
                return true;
            const secret = secretBearingCommandName(action.line);
            const images = action.images ?? [];
            const files = action.files ?? [];
            const carriesAttachments = images.length + files.length > 0;
            let settled = false;
            const settle = (acceptance, reason, deferUntilEmpty = false) => {
                if (settled)
                    return;
                settled = true;
                emitComposerReceipt(state, action.submissionId, carriesAttachments, acceptance, reason, { restore: secret === null && acceptance !== 'unknown', deferUntilEmpty });
            };
            if (state.inputStopped) {
                if (secret !== null) {
                    settle('not-accepted', t('submit.expired'));
                    retainInputDuringSwitch(state, { kind: 'text', text: secret });
                }
                else if (!carriesAttachments && action.submissionId !== undefined) {
                    settle('not-accepted', t('submit.expired'), true);
                }
                else {
                    retainInputDuringSwitch(state, carriesAttachments
                        ? { kind: 'image', text: action.line, submissionId: action.submissionId }
                        : { kind: 'text', text: action.line, ...(action.submissionId === undefined ? {} : { submissionId: action.submissionId }) });
                }
                return true;
            }
            const entry = currentLiveEntryOf(state);
            const agent = entry?.handle.agent;
            const bridge = entry?.commandBridge;
            const scope = agent?.ctx ?? ctx;
            const commands = scope.get('commands');
            if (entry === null || agent === undefined || bridge == null || commands === undefined
                || (action.sessionId !== undefined && action.sessionId !== agent.session.id)
                || (files.length > 0 && (action.submissionId === undefined || action.sessionId === undefined))) {
                settle('not-accepted', t('submit.expired'), true);
                return true;
            }
            const token = deliveryToken(state);
            const admitted = state.submitLane.stopEpoch(agent);
            const mode = agent.status === 'running' ? 'steer' : 'queue';
            const submitSteer = (text) => submitTextViaLane(state, agent, logger, text, mode, action.submissionId, undefined, admitted);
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
                    type: 'submit', text: question, images, files, submissionId: action.submissionId,
                }).catch(error => settle('not-accepted', error instanceof Error ? error.message : String(error), true));
                return true;
            }
            const keepPresetImages = images.length > 0 && files.length === 0 && state.presetAvailable
                && line.trim() === '/preset';
            const commandName = secret ?? /^\/[^\s]*/u.exec(line)?.[0] ?? '/';
            void (async () => {
                let batch;
                const admission = carriesAttachments ? trackCommandAdmission(entry) : undefined;
                try {
                    const outcome = await withCommandSubmission(session, action.submissionId, () => bridge.execute({ commands, submitSteer }, agent, line, carriesAttachments && !keepPresetImages ? async (signal) => {
                        if (!live())
                            throw new Error(t('submit.expired'));
                        if (images.length > 0) {
                            const model = agent.model.current();
                            const capability = model === undefined ? 'unknown' : await resolveCapability(scope, model.provider, model.model);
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
                            const ref = await saveSelectedFile(ctx, agent, file, signal, live);
                            if (batch !== undefined)
                                items.push({ order: file.order, attachment: batch.stage(ref) });
                        }
                        if (!live())
                            throw new Error(t('submit.expired'));
                        return items.sort((a, b) => a.order - b.order).map(item => item.attachment);
                    } : undefined, admission?.signal), action.values);
                    // The FIFO owns the receipt, including draft recovery on a late stop.
                    if (outcome.kind === 'submitted')
                        return;
                    if (outcome.kind === 'executed') {
                        const rejected = outcome.outcome === 'error';
                        if (keepPresetImages && !rejected && action.submissionId !== undefined) {
                            settled = true;
                            pushControlNew(state, {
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
                        submitOrdinaryUserMessage(ctx, state, logger, agent, action.line, images, action.submissionId, undefined, files, undefined, admitted);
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