import { ReasoningEffortId } from '@deepseek-ai/dsh-llm';
import { t } from '../i18n.js';
import { pushCommandResult } from '../lifecycle.js';
import { commandExitDrafts } from '../runtime/command-attachments.js';
import { deliveryAllowed, deliveryToken } from '../runtime/session-transition.js';
import { isUserQueueRow, messageId, messageTextParts } from '../runtime/submission-queue.js';
import { sameModelSelection } from '../runtime/state.js';
import { confirmedDefault, currentDefault, issueMessage, listProviderModels, modelDirectory, modelIssue, readSelectableRoute, resolveRouteInfo, waitForModelRead, } from '../runtime/model-catalog.js';
import { beginModelPick, closeModelPanel, ownsModelPanel, pushModelDetail, pushModelPickerResult, refreshModelPanel, showEfforts, } from '../runtime/model-panel.js';
/** A newer intent supersedes a read even when the model changed away and back. */
function selectionIntent(state) {
    const owner = deliveryToken(state);
    const expectedEntry = owner.entry;
    if (!expectedEntry)
        return;
    const agent = expectedEntry.handle.agent;
    const previous = agent.model.current();
    const intent = ++expectedEntry.modelSelectionIntent;
    const modelSelectionIntentHeld = () => expectedEntry.modelSelectionIntent === intent;
    const current = () => deliveryAllowed(state, owner) && modelSelectionIntentHeld()
        && sameModelSelection(previous, agent.model.current());
    return { owner, entry: expectedEntry, agent, previous, intent, current };
}
function queuedImages({ entry, agent }) {
    const ids = new Set();
    const inbox = agent.inbox;
    if (inbox) {
        for (const message of [...inbox.nextStep, ...inbox.nextTurn]) {
            if (isUserQueueRow(message) && messageTextParts(message).images)
                ids.add(messageId(message) ?? '?');
        }
    }
    for (const item of entry.submitLane.snapshot())
        if (item.hasImages)
            ids.add(item.id);
    return [...ids];
}
/** The host serializes saves. Settlement and readback belong to this write even if its view is gone. */
async function saveDefault(ctx, state, logger, action, selection, route) {
    const { owner, entry, agent, intent } = action;
    let failed = false;
    try {
        await ctx.get('agentDefaultModel')?.saveSelection(selection);
    }
    catch {
        failed = true;
    }
    const saved = confirmedDefault(ctx, selection);
    const visible = deliveryAllowed(state, owner);
    if (visible)
        refreshModelPanel(ctx, state, null);
    if (!visible || entry.modelSelectionAppliedIntent !== intent || !sameModelSelection(agent.model.current(), selection)) {
        if (!saved)
            logger.warn(`[dsh-build-tui] default model unconfirmed for ${visible ? 'superseded selection' : 'background session'}`);
        return;
    }
    if (saved) {
        pushCommandResult(state, t('model.switched', { route }), 'success', true);
    }
    else if (failed) {
        pushCommandResult(state, t('model.save_failed', { route }), 'warning', true);
    }
    else {
        pushCommandResult(state, t('model.not_saved', { route }), 'warning', true);
    }
}
function invalidEffort(model, value, efforts) {
    if (efforts.some(row => row.id === value))
        return;
    if (!efforts.length)
        return t('model.effort_removed');
    return t('model.effort_invalid', { model, effort: value, levels: efforts.map(row => row.id).join(', ') });
}
/** Admission and selection share a lane. Re-read the exact advertised route after any wait in that lane. */
export function applyModelSelection(ctx, state, logger, provider, model, reasoningEffort, revision, scope = 'session', picker) {
    const { requestId, snapshotId } = picker ?? {};
    const fail = (text, outcome = 'error') => {
        if (requestId)
            pushModelPickerResult(state, { stage: 'failed', requestId, text, outcome });
        else
            pushCommandResult(state, text, outcome, true);
    };
    if (revision !== state.modelCatalogRevision || (picker && !ownsModelPanel(state, picker.snapshotId))) {
        return fail(t('model.expired'), 'warning');
    }
    if (scope === 'profile' && state.sideParent)
        return fail(t('side.main_action'));
    const action = selectionIntent(state);
    if (!action)
        return fail(t('model.session_expired'), 'warning');
    const { entry, previous, intent, current, agent } = action;
    const drafts = picker?.values?.imageDrafts ?? commandExitDrafts(entry.session)?.imageDrafts ?? [];
    const signal = picker && beginModelPick(state, picker.snapshotId);
    if (picker && !signal)
        return;
    const cancelled = () => {
        if (requestId && !signal?.aborted && deliveryAllowed(state, action.owner))
            fail(t('model.expired'), 'warning');
    };
    const valid = () => {
        if (signal?.aborted)
            return false;
        if (!current()) {
            cancelled();
            return false;
        }
        if (revision === state.modelCatalogRevision)
            return true;
        fail(t('model.expired'), 'warning');
        return false;
    };
    entry.submitLane.enqueue(current, async () => {
        if (!valid())
            return;
        const llm = ctx.get('llm');
        if (!llm?.resolveCallConfig)
            return fail(t('model.unavailable'));
        const info = await readSelectableRoute(ctx, provider, model, signal);
        if (!valid())
            return;
        if (info.issue)
            return fail(issueMessage(info.issue, model));
        if (reasoningEffort !== undefined) {
            const invalid = invalidEffort(model, reasoningEffort, info.efforts);
            if (invalid)
                return fail(invalid);
        }
        const selection = {
            provider, model, ...(reasoningEffort === undefined ? {} : { reasoningEffort: ReasoningEffortId(reasoningEffort) }),
        };
        try {
            const resolved = await waitForModelRead(llm.resolveCallConfig(selection, signal), signal);
            if (!valid())
                return;
            if (resolved.provider !== provider || resolved.model !== model)
                return fail(t('model.expired'), 'warning');
            if (reasoningEffort !== undefined && resolved.reasoningEffort !== reasoningEffort) {
                return fail(t('model.effort_removed'));
            }
            if (info.capability !== 'supported' && (previous?.provider !== provider || previous.model !== model)) {
                const queued = queuedImages(action);
                if (queued.length || drafts.length) {
                    pushModelPickerResult(state, { stage: 'image', requestId, provider, model, capability: info.capability, drafts, queued });
                    return;
                }
            }
            // A materialized adapter default belongs to the request, never to the user's selection.
            agent.model.select(selection);
            if (!sameModelSelection(selection, agent.model.current()))
                return fail(t('model.expired'), 'warning');
        }
        catch (error) {
            if (valid())
                fail(issueMessage(modelIssue(error), model));
            return;
        }
        entry.modelSelectionAppliedIntent = intent;
        if (requestId)
            pushModelPickerResult(state, { stage: 'applied', requestId });
        if (snapshotId !== undefined)
            closeModelPanel(state, snapshotId);
        void pushModelDetail(ctx, state, provider, model, info.capability);
        void entry.snapshotBuilder?.refresh();
        const route = `${provider}/${model}${reasoningEffort === undefined ? '' : ` (${reasoningEffort})`}`;
        if (scope === 'profile')
            void saveDefault(ctx, state, logger, action, selection, route);
        else
            pushCommandResult(state, t('model.session_switched', { route }), 'success', true);
    }, () => {
        logger.error('[dsh-build-tui] model selection failed');
        if (valid())
            fail(t('model.unavailable'));
    }, cancelled);
}
async function chainFlatPick(ctx, state, action) {
    const { provider, model, revision, scope = 'session', requestId, snapshotId } = action;
    const fail = (text, outcome) => pushModelPickerResult(state, { stage: 'failed', requestId, text, outcome });
    if (revision !== state.modelCatalogRevision)
        return fail(t('model.expired'), 'warning');
    const signal = beginModelPick(state, snapshotId);
    if (!signal)
        return;
    const intent = selectionIntent(state);
    if (!intent)
        return fail(t('model.session_expired'), 'warning');
    const info = await readSelectableRoute(ctx, provider, model, signal);
    if (signal.aborted || !deliveryAllowed(state, intent.owner))
        return;
    if (!intent.current())
        return pushModelPickerResult(state, { stage: 'failed', requestId });
    if (revision !== state.modelCatalogRevision)
        return fail(t('model.expired'), 'warning');
    if (info.issue)
        return fail(issueMessage(info.issue, model), 'error');
    const saved = state.sideParent ? undefined : currentDefault(ctx);
    const choices = scope === 'profile' ? [saved, intent.previous] : [intent.previous, saved];
    const preferred = choices.find(s => s?.provider === provider && s.model === model);
    if (info.efforts.length === 0 && preferred?.reasoningEffort === undefined) {
        return pushModelPickerResult(state, { stage: 'resolved', requestId, provider, model, revision });
    }
    showEfforts(ctx, state, { requestId, snapshotId, provider, model, scope, ...info });
}
const rejected = (text) => ({ status: 'rejected', text, outcome: 'error' });
const handled = { status: 'applied' };
export async function runModelDirectSwitch(ctx, state, logger, name, effort) {
    const revision = state.modelCatalogRevision;
    const action = selectionIntent(state);
    if (!action)
        return rejected(t('model.session_expired'));
    const { previous, current } = action;
    let groups;
    try {
        groups = await Promise.all(modelDirectory(ctx).map(entry => listProviderModels(ctx, entry)));
    }
    catch (error) {
        return current() ? rejected(issueMessage(modelIssue(error), name)) : handled;
    }
    if (!current())
        return handled;
    if (revision !== state.modelCatalogRevision)
        return rejected(t('model.expired'));
    const hits = groups.filter(group => group.models.some(row => row.id === name));
    const local = hits.find(group => group.provider === previous?.provider);
    if (!local && previous?.model === name) {
        const group = groups.find(group => group.provider === previous.provider);
        return rejected(issueMessage(group?.issue ?? 'removed', name));
    }
    if (!local && hits.length > 1) {
        return rejected(t('model.ambiguous', { name, candidates: hits.map(hit => `${hit.provider}/${name}`).join(', ') }));
    }
    if (!local && groups.some(group => group.issue === 'unavailable')) {
        return rejected(t('model.catalog_incomplete', { name }));
    }
    const provider = (local ?? hits[0])?.provider;
    if (!provider) {
        const issue = groups.find(group => group.provider === previous?.provider)?.issue
            ?? (groups.length && groups.every(group => group.issue === 'unauthorized') ? 'unauthorized' : 'removed');
        return rejected(issueMessage(issue, name));
    }
    const saved = state.sideParent ? undefined : currentDefault(ctx);
    const inherited = [previous, saved].find(s => s?.provider === provider && s.model === name);
    const desired = effort === undefined ? inherited?.reasoningEffort : effort.toLowerCase() === 'auto' ? undefined : effort;
    const info = await resolveRouteInfo(ctx, provider, name);
    if (!current())
        return handled;
    if (revision !== state.modelCatalogRevision)
        return rejected(t('model.expired'));
    if (info.issue)
        return rejected(issueMessage(info.issue, name));
    if (desired !== undefined) {
        const invalid = invalidEffort(name, desired, info.efforts);
        if (invalid)
            return rejected(invalid);
    }
    applyModelSelection(ctx, state, logger, provider, name, desired, revision);
    return handled;
}
export async function runEffortCommand(ctx, state, logger, arg) {
    const action = selectionIntent(state);
    const selected = action?.previous;
    if (!action || !selected)
        return { status: 'rejected', text: t('model.effort_no_current') };
    const { provider, model } = selected;
    const revision = state.modelCatalogRevision;
    const info = await readSelectableRoute(ctx, provider, model);
    if (!action.current())
        return handled;
    if (revision !== state.modelCatalogRevision)
        return rejected(t('model.expired'));
    if (info.issue)
        return rejected(issueMessage(info.issue, model));
    if (arg === undefined) {
        if (!info.efforts.length && selected.reasoningEffort === undefined) {
            return { status: 'rejected', text: t('model.no_reasoning_current') };
        }
        showEfforts(ctx, state, { provider, model, scope: 'session', ...info });
        return handled;
    }
    const desired = arg.toLowerCase() === 'auto' ? undefined : arg;
    if (desired !== undefined) {
        const invalid = invalidEffort(model, desired, info.efforts);
        if (invalid)
            return rejected(invalid);
    }
    applyModelSelection(ctx, state, logger, provider, model, desired, revision);
    return handled;
}
/**
 * `/thinking [on|off]` 的 TS 侧实现。
 *
 * Thinking 是**用户级**设置，唯一写入/提交状态归 `ThinkingSetting`（进程级
 * 协调器）：它持有单次写入令牌、最后一次已提交值和 revision，并在写前/写后
 * 读取 user 层确认。`recomputeSettings` 仍是唯一投影入口，pending 期间只把
 * Thinking 字段保持在已提交值，language/display/status 等照常投影，并发通知
 * 不丢；旧写入的迟到回调因 token 不匹配不会触碰新写入或新会话。
 *
 * 命令层只把协调器的结构化结果翻译成本地化提示；不自己读/写 settings，
 * 也不启动定时重试或跨会话清理。
 */
export async function runThinkingCommand(state, logger, mode) {
    void logger;
    const setting = state.thinkingSetting;
    if (state.disposed || setting === null || setting === undefined) {
        return { status: 'rejected', text: t('cmd.thinking.unavailable'), outcome: 'error' };
    }
    const desiredCollapsed = mode === undefined ? setting.project() !== 'collapsed' : mode === 'off';
    const result = await setting.request(desiredCollapsed);
    switch (result.kind) {
        case 'confirmed':
            return {
                status: 'applied',
                text: t(result.refreshFailed
                    ? 'cmd.thinking.refresh_failed'
                    : desiredCollapsed
                        ? 'cmd.thinking.off'
                        : 'cmd.thinking.on'),
                ...(result.refreshFailed ? { outcome: 'warning' } : {}),
            };
        case 'dropped':
            return { status: 'rejected', text: t('cmd.thinking.failed'), outcome: 'error' };
        case 'unconfirmed':
            return { status: 'rejected', text: t('cmd.thinking.unconfirmed'), outcome: 'warning' };
        case 'busy':
            return { status: 'rejected', text: t('cmd.thinking.busy'), outcome: 'warning' };
        case 'timed-out':
            return { status: 'rejected', text: t('cmd.thinking.write_pending'), outcome: 'warning' };
        case 'read-failed':
            return { status: 'rejected', text: t('cmd.thinking.read_failed'), outcome: 'error' };
        case 'disposed':
            return { status: 'rejected', text: t('cmd.thinking.unavailable'), outcome: 'error' };
        case 'stale':
            return { status: 'rejected', text: t('cmd.thinking.superseded'), outcome: 'warning' };
        case 'write-error':
            if (result.attribution === 'not-written') {
                return {
                    status: 'rejected',
                    text: t(result.conflict ? 'cmd.thinking.conflict' : 'cmd.thinking.failed'),
                    outcome: 'error',
                };
            }
            return {
                status: 'rejected',
                text: t('cmd.thinking.write_error_unattributed'),
                outcome: 'warning',
            };
    }
}
export function handleModelPickerAction(ctx, state, logger, action) {
    switch (action.type) {
        case 'model-pick-model': {
            if (state.disposed || !action.provider || !action.model || !action.requestId)
                return true;
            void chainFlatPick(ctx, state, action).catch(() => {
                logger.error('[dsh-build-tui] model capability lookup failed');
                if (ownsModelPanel(state, action.snapshotId)) {
                    pushModelPickerResult(state, { stage: 'failed', requestId: action.requestId, text: t('model.unavailable'), outcome: 'error' });
                }
            });
            return true;
        }
        case 'model-close':
            if (Number.isSafeInteger(action.snapshotId))
                closeModelPanel(state, action.snapshotId);
            return true;
        case 'model-apply': {
            if (state.disposed || action.provider === undefined || action.model === undefined)
                return true;
            applyModelSelection(ctx, state, logger, action.provider, action.model, action.reasoningEffort, action.revision, action.scope, action);
            return true;
        }
        default:
            return false;
    }
}
//# sourceMappingURL=model.js.map