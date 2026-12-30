import { deliveryAllowed, deliveryToken } from '../runtime/session-transition.js';
import { captureSurfaceOwnership, pushModelDetail, pushModelPickerResult, resolveRouteInfo, surfaceOwnershipHeld, } from '../pickers.js';
import { pushCommandResult } from '../lifecycle.js';
import { ReasoningEffortId } from '@deepseek-ai/dsh-llm';
import { currentLiveEntryOf, sameModelSelection } from '../runtime/state.js';
import { t } from '../i18n.js';
/**
 * Per-session latest-intent token. Every model/effort command takes a new
 * intent at admission; async work must still match it at every delivery
 * boundary. A newer intent (even one whose later admission fails) wins over a
 * late older result; a completed apply also bumps the token.
 */
function nextModelSelectionIntent(entry) {
    entry.modelSelectionIntent += 1;
    return entry.modelSelectionIntent;
}
function modelSelectionIntentHeld(entry, intent) {
    return entry.modelSelectionIntent === intent;
}
/** Validate and select on the same lane as message admission. */
export function applyModelSelection(ctx, state, logger, provider, model, reasoningEffort, revision, scope = 'session') {
    const expectedEntry = currentLiveEntryOf(state);
    if (expectedEntry === null) {
        pushCommandResult(state, t('model.session_expired'), 'warning', true);
        return;
    }
    const agentModel = expectedEntry.handle.agent.model;
    const intent = nextModelSelectionIntent(expectedEntry);
    const token = deliveryToken(state);
    const previous = agentModel.current();
    const ownsAction = () => deliveryAllowed(state, token) && modelSelectionIntentHeld(expectedEntry, intent);
    const stillCurrent = () => ownsAction() && sameModelSelection(previous, agentModel.current());
    expectedEntry.submitLane.enqueue(stillCurrent, async () => {
        if (revision !== state.modelCatalogRevision) {
            pushCommandResult(state, t('model.expired'), 'warning', true);
            return;
        }
        const llm = ctx.get('llm');
        if (llm === undefined || typeof llm.resolveCallConfig !== 'function') {
            pushCommandResult(state, t('model.unavailable'), 'error', true);
            return;
        }
        const desired = {
            provider,
            model,
            ...(reasoningEffort === undefined ? {} : { reasoningEffort: ReasoningEffortId(reasoningEffort) }),
        };
        try {
            const resolved = await llm.resolveCallConfig(desired, new AbortController().signal);
            if (!stillCurrent()) {
                logger.warn(`[dsh-build-tui] model apply dropped for session ${expectedEntry.sessionId}: the session or selection changed`);
                return;
            }
            if (revision !== state.modelCatalogRevision) {
                pushCommandResult(state, t('model.expired'), 'warning', true);
                return;
            }
            // resolveCallConfig materializes request defaults. Persist only the
            // explicit effort, so Auto still follows the adapter on every step.
            const selection = { ...desired, provider: resolved.provider, model: resolved.model };
            agentModel.select(selection);
            expectedEntry.modelSelectionAppliedIntent = intent;
            const route = `${selection.provider}/${selection.model}${reasoningEffort === undefined ? '' : ` (${reasoningEffort})`}`;
            void pushModelDetail(ctx, state, selection.provider, selection.model);
            void expectedEntry.snapshotBuilder?.refresh();
            if (scope !== 'profile') {
                pushCommandResult(state, t('model.session_switched', { route }), 'success', true);
                return;
            }
            const stillApplied = () => deliveryAllowed(state, token)
                && expectedEntry.modelSelectionAppliedIntent === intent
                && sameModelSelection(agentModel.current(), selection);
            const defaultModel = ctx.get('agentDefaultModel');
            // The host can fulfill without writing (no editor or no owning
            // entry). Verify against the editor's on-disk profile projection.
            const editor = ctx.get('configEditor');
            const saveDefault = async () => {
                try {
                    await defaultModel?.saveSelection(selection);
                    if (!stillApplied())
                        return;
                    const rows = editor?.configuration().filter(({ entry }) => entry.options.id === 'agent-default-model'
                        || entry.options.name === '@deepseek-ai/dsh-agent-default-model') ?? [];
                    const row = rows.length === 1 ? rows[0] : undefined;
                    const saved = row === undefined ? undefined
                        : Object.hasOwn(row.override, 'model') ? row.override : row.inherited;
                    if (!sameModelSelection(defaultModel?.currentSelection?.(), selection)
                        || saved?.provider !== selection.provider || saved.model !== selection.model
                        || saved.reasoningEffort !== selection.reasoningEffort) {
                        pushCommandResult(state, t('model.not_saved', { route }), 'warning', true);
                        return;
                    }
                    pushCommandResult(state, t('model.switched', { route }), 'success', true);
                }
                catch (error) {
                    const message = error instanceof Error ? error.message : String(error);
                    if (!deliveryAllowed(state, token)) {
                        logger.warn(`[dsh-build-tui] model save failed for background session ${expectedEntry.sessionId}: ${message}`);
                    }
                    else if (!stillApplied()) {
                        logger.warn(`[dsh-build-tui] model save failed for superseded selection (${route}): ${message}`);
                    }
                    else {
                        pushCommandResult(state, t('model.save_failed', { route, error: message }), 'warning', true);
                    }
                }
            };
            void saveDefault();
        }
        catch (error) {
            if (!stillCurrent()) {
                logger.warn(`[dsh-build-tui] model apply failed for an old window/selection (${expectedEntry.sessionId}): ${error instanceof Error ? error.message : String(error)}`);
                return;
            }
            if (revision !== state.modelCatalogRevision) {
                pushCommandResult(state, t('model.expired'), 'warning', true);
                return;
            }
            pushCommandResult(state, t('model.switch_failed', { error: error instanceof Error ? error.message : String(error) }), 'error', true);
        }
    }, (error) => logger.error(`[dsh-build-tui] submit lane task failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}`));
}
/** Resolve the catalog row before the picker advances or sends an apply. */
async function chainFlatPick(ctx, state, action) {
    const { provider, model, revision, scope = 'session', requestId } = action;
    const fail = (text, outcome) => {
        pushModelPickerResult(state, { stage: 'failed', requestId, text, outcome });
    };
    if (revision !== state.modelCatalogRevision) {
        fail(t('model.expired'), 'warning');
        return;
    }
    const owned = captureSurfaceOwnership(state);
    const entry = owned.entry;
    if (entry === null) {
        fail(t('model.session_expired'), 'warning');
        return;
    }
    const selection = entry.handle.agent.model.current();
    const intent = nextModelSelectionIntent(entry);
    const info = await resolveRouteInfo(ctx, provider, model);
    if (!surfaceOwnershipHeld(state, owned))
        return;
    if (!modelSelectionIntentHeld(entry, intent) || !sameModelSelection(entry.handle.agent.model.current(), selection)) {
        pushModelPickerResult(state, { stage: 'failed', requestId });
        return;
    }
    if (revision !== state.modelCatalogRevision) {
        fail(t('model.expired'), 'warning');
        return;
    }
    if (info === null) {
        fail(t('model.capability_unavailable'), 'error');
        return;
    }
    const efforts = info.reasoning?.efforts ?? [];
    if (efforts.length === 0) {
        pushModelPickerResult(state, { stage: 'resolved', requestId, provider, model, revision });
        return;
    }
    pushModelPickerResult(state, {
        stage: 'reasoning', requestId, provider, model, revision, scope, efforts,
        saved: ctx.get('agentDefaultModel')?.currentSelection?.(),
    });
}
/** Adapter ids are opaque. Auto omits the explicit effort from the selection. */
function requestedEffort(model, value, efforts) {
    if (value.toLowerCase() === 'auto')
        return { accepted: true };
    if (efforts.some(({ id }) => id === value))
        return { accepted: true, effort: value };
    return {
        accepted: false,
        outcome: {
            status: 'rejected',
            text: t('model.effort_invalid', {
                model,
                effort: value,
                levels: ['auto', ...efforts.map(({ id }) => id)].join(', '),
            }),
            outcome: 'error',
        },
    };
}
/** Resolve the named model in the current provider first, then the catalog. */
export async function runModelDirectSwitch(ctx, state, logger, name, effort) {
    const llm = ctx.get('llm');
    const revisionAtEntry = state.modelCatalogRevision;
    const owned = captureSurfaceOwnership(state);
    if (llm === undefined || typeof llm.listModels !== 'function') {
        return { status: 'rejected', text: t('model.unavailable'), outcome: 'error' };
    }
    const entry = currentLiveEntryOf(state);
    const selection = entry?.handle.agent.model.current();
    const intent = entry === null ? 0 : nextModelSelectionIntent(entry);
    const stillFresh = () => surfaceOwnershipHeld(state, owned)
        && (entry === null || (currentLiveEntryOf(state) === entry
            && modelSelectionIntentHeld(entry, intent)
            && sameModelSelection(entry.handle.agent.model.current(), selection)));
    const dropStale = () => {
        logger.warn('[dsh-build-tui] /model dropped: a newer model selection intent exists');
        return { status: 'applied' };
    };
    let provider;
    {
        const currentProvider = selection?.provider;
        const otherHits = [];
        // 任一 provider 目录读失败 → 本轮枚举不完整（跳过继续扫，但
        // 唯一性主张要凭完整证据——见下方解析的 fail-closed 分支）。
        let scanIncomplete = false;
        for (const p of llm.listProviders?.() ?? []) {
            let models;
            try {
                models = await llm.listModels(p.id, new AbortController().signal);
            }
            catch {
                // 单 provider 目录读失败不中断遍历（advisory，跳过继续扫）。
                scanIncomplete = true;
                continue;
            }
            const hit = models.find((m) => m.id === name);
            if (hit === undefined)
                continue;
            const routed = hit.provider ?? p.id;
            if (currentProvider !== undefined && routed === currentProvider) {
                provider = routed; // ① 当前 provider 的同 id 优先于枚举顺序。
                break;
            }
            if (!otherHits.includes(routed))
                otherHits.push(routed);
        }
        if (!stillFresh())
            return dropStale();
        if (provider === undefined) {
            if (otherHits.length > 1) {
                // ② 多个其它 provider 命中 → 歧义拒绝（不猜枚举顺序）。
                return {
                    status: 'rejected',
                    text: t('model.ambiguous', {
                        name,
                        candidates: otherHits.map((h) => `${h}/${name}`).join(', '),
                    }),
                    outcome: 'error',
                };
            }
            if (scanIncomplete && otherHits.length === 1) {
                // 不完整枚举上的「唯一可见命中」≠「唯一存在命中」——被跳过
                // 的 provider 可能正是当前 provider（归属翻转）或藏着第二候选，③的
                // 独占前提不成立 → 可重试拒绝（fail-closed，与 resolveRouteInfo
                // 同姿态；不复用 model.ambiguous，其断言复数此时只是可能）。
                return {
                    status: 'rejected',
                    text: t('model.catalog_incomplete', { name }),
                    outcome: 'error',
                };
            }
            provider = otherHits[0]; // ③ 唯一其它 provider 命中才用之；空 → 走回退。
        }
    }
    provider ??= selection?.provider;
    if (provider === undefined) {
        return { status: 'rejected', text: t('model.no_provider', { name }), outcome: 'error' };
    }
    const saved = ctx.get('agentDefaultModel')?.currentSelection?.();
    const sameRoute = selection?.provider === provider && selection.model === name;
    let desired;
    if (effort === undefined && sameRoute) {
        desired = selection.reasoningEffort;
    }
    else if (effort !== undefined && effort.toLowerCase() !== 'auto') {
        const info = await resolveRouteInfo(ctx, provider, name);
        if (!stillFresh())
            return dropStale();
        if (info === null) {
            return { status: 'rejected', text: t('model.capability_unavailable'), outcome: 'error' };
        }
        const validated = requestedEffort(name, effort, info.reasoning?.efforts ?? []);
        if (!validated.accepted)
            return validated.outcome;
        desired = validated.effort;
    }
    else if (effort === undefined && saved?.provider === provider && saved.model === name && saved.reasoningEffort !== undefined) {
        const info = await resolveRouteInfo(ctx, provider, name);
        if (!stillFresh())
            return dropStale();
        if (info?.reasoning?.efforts.some(({ id }) => id === saved.reasoningEffort)) {
            desired = saved.reasoningEffort;
        }
    }
    if (!stillFresh())
        return dropStale();
    applyModelSelection(ctx, state, logger, provider, name, desired, revisionAtEntry);
    return { status: 'applied' };
}
/**
 * `/effort [档位]` 的 TS 侧实现。无参：当前模型读 efforts 枚举——
 * reasoning 模型推 effort 子阶段浮层（面板即反馈，applied 臂结算空手）；
 * 非 reasoning 模型给中性提示（无 outcome 前缀）。带参：同一枚举校验，
 * 合法则原地改当前模型的 effort（provider/model 不变，走同一 apply 本体）。
 *
 * revision 与所有权都在首个 await 前捕获——推浮层用
 * 入口代际（不自赋最新），apply 本体在 lane 内按代际拒绝；await 窗口内
 * rebind 的旧命令静默放弃（不向新会话推浮层/入 lane）。
 */
export async function runEffortCommand(ctx, state, logger, arg) {
    const entry = currentLiveEntryOf(state);
    const selection = entry?.handle.agent.model.current();
    if (entry === null || selection === undefined
        || typeof selection.provider !== 'string' || typeof selection.model !== 'string') {
        return { status: 'rejected', text: t('model.effort_no_current') };
    }
    const revisionAtEntry = state.modelCatalogRevision;
    const owned = captureSurfaceOwnership(state);
    // Latest-intent boundary: a newer model/effort command (or a completed
    // apply) invalidates this result even before it reaches the lane.
    const intent = nextModelSelectionIntent(entry);
    const stillFresh = () => surfaceOwnershipHeld(state, owned)
        && currentLiveEntryOf(state) === entry
        && modelSelectionIntentHeld(entry, intent)
        && sameModelSelection(entry.handle.agent.model.current(), selection);
    const dropStale = (stage) => {
        logger.warn(`[dsh-build-tui] /effort dropped at ${stage}: session ${entry.sessionId} has a newer model selection intent`);
        return { status: 'applied' };
    };
    const info = await resolveRouteInfo(ctx, selection.provider, selection.model);
    if (!stillFresh())
        return dropStale('metadata');
    if (revisionAtEntry !== state.modelCatalogRevision) {
        return { status: 'rejected', text: t('model.expired'), outcome: 'warning' };
    }
    if (info === null) {
        return { status: 'rejected', text: t('model.capability_unavailable'), outcome: 'error' };
    }
    const efforts = info.reasoning?.efforts ?? [];
    if (efforts.length === 0) {
        return { status: 'rejected', text: t('model.no_reasoning_current') };
    }
    if (arg === undefined) {
        pushModelPickerResult(state, {
            stage: 'reasoning', provider: selection.provider, model: selection.model,
            revision: revisionAtEntry, scope: 'session', efforts,
            saved: ctx.get('agentDefaultModel')?.currentSelection?.(),
        });
        return { status: 'applied' };
    }
    const validated = requestedEffort(selection.model, arg, efforts);
    if (!validated.accepted)
        return validated.outcome;
    applyModelSelection(ctx, state, logger, selection.provider, selection.model, validated.effort, revisionAtEntry);
    return { status: 'applied' };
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
            void chainFlatPick(ctx, state, action).catch((error) => {
                logger.error(`[dsh-build-tui] model capability lookup failed: ${String(error)}`);
            });
            return true;
        }
        case 'model-apply': {
            // `/model` picker effort 子阶段确认 —— 旧 revision 拒绝（catalog
            // 已变）；应用本体抽为 `applyModelSelection`，直切路径
            // （`/model <name> [effort]`、`/effort <档位>`）复用同一函数。
            if (state.disposed || action.provider === undefined || action.model === undefined)
                return true;
            applyModelSelection(ctx, state, logger, action.provider, action.model, action.reasoningEffort, action.revision, action.scope);
            return true;
        }
        default:
            return false;
    }
}
//# sourceMappingURL=model.js.map