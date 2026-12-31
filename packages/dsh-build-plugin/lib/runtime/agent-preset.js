import { isBuiltInPreset, presetDisplayText } from '@deepseek-ai/dsh-agent-preset-registry/display';
import { t } from '../i18n.js';
import { pushCommandResult } from '../lifecycle.js';
import { cleanDisplayText } from './change-safety.js';
import { diagnosticText } from './model-diagnostics.js';
import { liveBlank } from './resume-summary.js';
import { inspectLeave } from './leave.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { pushControlNew } from './session-startup.js';
import { deliveryAllowed, deliveryToken } from './session-transition.js';
import { currentLiveEntryOf } from './state.js';
const SETTINGS_ENTRY = 'agent-preset-registry';
export function composePreset(ctx, mode) {
    const presets = ctx.get('agentPresets');
    const id = mode === 'new' ? presets?.defaultId : undefined;
    return {
        id,
        setup: async (agentCtx, agent) => {
            if (presets === undefined)
                return;
            const target = id ?? presets.presetForSession(agent.session) ?? presets.defaultId;
            await presets.mount(agentCtx, target);
        },
    };
}
function started(ctx, agent) {
    return agent.status === 'running' || agent.inbox.nextTurn.length > 0 || agent.inbox.nextStep.length > 0
        || liveBlank(ctx, agent.session) !== true;
}
function publish(state, kind, payload) {
    pushControlNew(state, { seq: RESYNC_CONTROL_SEQ, kind, payload, control: true });
}
function presetText(row) {
    const { name, description } = presetDisplayText(row, t);
    return { name: cleanDisplayText(name), description: cleanDisplayText(description ?? '') };
}
// IDs travel back as write targets. Never substitute a sanitized alias.
function presetId(id) {
    return id && cleanDisplayText(id) === id ? id : null;
}
export async function pushAgentPreset(ctx, state, agent, surface = 'badge') {
    const presets = ctx.get('agentPresets');
    const token = deliveryToken(state);
    const window = state.deliveredWindow;
    if (window?.sessionId !== agent.id || token.entry?.handle.agent !== agent)
        return;
    const live = () => state.deliveredWindow === window && (surface === 'badge'
        ? !state.disposed && currentLiveEntryOf(state) === token.entry
        : deliveryAllowed(state, token));
    if (!live())
        return;
    const settingsRequest = typeof surface === 'object' ? surface.settingsRequest : undefined;
    const unavailable = (message) => {
        publish(state, 'agent_preset_default', { name: null, canOpen: presets !== undefined });
        if (settingsRequest !== undefined) {
            publish(state, 'agent_preset_open_failed', { requestId: settingsRequest, message });
        }
        else if (surface === 'picker') {
            pushCommandResult(state, message, 'error');
        }
    };
    if (presets === undefined) {
        unavailable(t('preset.unavailable'));
        return;
    }
    try {
        const rows = await presets.list();
        if (!live())
            return;
        const id = presets.presetForSession(agent.session) ?? presets.composedPreset(agent.ctx);
        const current = rows.find(row => row.id === id);
        const name = current === undefined ? id && cleanDisplayText(id) : presetText(current).name;
        const locked = started(ctx, agent);
        const defaultId = presets.defaultId;
        const defaultRow = rows.find(row => row.id === defaultId);
        publish(state, 'agent_preset_default', {
            id: presetId(defaultId),
            explicit: presetId(presets.config.selectedDefault.get()),
            name: defaultRow === undefined ? null : presetText(defaultRow).name,
            canOpen: true,
        });
        publish(state, 'agent_preset', {
            ...(name === undefined ? {} : { name }),
            suggest: presets.config.selectedDefault.get() === undefined,
            locked,
            isDefault: id === undefined || id === defaultId,
        });
        if (surface === 'badge')
            return;
        publish(state, 'agent_preset_picker', {
            current: presetId(id),
            defaultId: presetId(defaultId),
            defaultOnly: locked || settingsRequest !== undefined,
            ...(settingsRequest === undefined ? {} : { settingsRequest }),
            window: { sessionId: window.sessionId, generation: window.generation },
            rows: rows.filter(row => presetId(row.id)).map(row => ({
                id: row.id,
                ...presetText(row),
                ...(isBuiltInPreset(row) ? { summary: t(`preset.summary.${row.id}`) } : {}),
                ...(row.broken === undefined ? {} : { error: diagnosticText(row.broken) }),
            })),
        });
    }
    catch (error) {
        if (live())
            unavailable(t('preset.list_failed', { error: diagnosticText(String(error)) }));
    }
}
async function persistDefaultPreset(settings, presets, id, baseline) {
    const descriptor = settings.describe({ redactSecrets: true }).find(view => String(view.ns) === SETTINGS_ENTRY);
    if (descriptor === undefined)
        throw new Error(t('preset.settings_missing'));
    if (baseline && (presets.config.selectedDefault.get() ?? null) !== baseline.explicit) {
        throw Object.assign(new Error(t('settings.conflict')), { code: 'SETTINGS_CONFLICT' });
    }
    try {
        await settings.update(SETTINGS_ENTRY, { selectedDefault: id }, descriptor.revision);
    }
    catch (error) {
        if (error instanceof Error && 'code' in error
            && (error.code === 'EACCES' || error.code === 'EPERM' || error.code === 'EROFS')) {
            throw new Error(t('preset.settings_not_writable'), { cause: error });
        }
        throw error;
    }
    if (presets.config.selectedDefault.get() !== id || presets.defaultId !== id) {
        throw new Error(t('preset.settings_missing'));
    }
}
export function bindDefaultPresetSave(ctx, state) {
    const presets = ctx.get('agentPresets');
    const settings = ctx.settings;
    return async (id, baseline, live, timedOut) => {
        if (!presets)
            throw new Error(t('preset.unavailable'));
        const row = (await presets.list()).find(row => row.id === id);
        if (timedOut() || !live())
            throw new Error(t('preset.settings_missing'));
        if (!row)
            throw new Error(t('preset.missing', { id }));
        if (row.broken !== undefined)
            throw new Error(diagnosticText(row.broken));
        await persistDefaultPreset(settings, presets, id, baseline);
        if (live()) {
            publish(state, 'agent_preset_default', { id, explicit: id, name: presetText(row).name, canOpen: true });
        }
    };
}
export function applyAgentPreset(ctx, state, action) {
    const token = deliveryToken(state);
    const agent = token.entry?.handle.agent;
    const window = state.deliveredWindow;
    const presets = ctx.get('agentPresets');
    const live = () => state.deliveredWindow === window && deliveryAllowed(state, token);
    if (action.scope !== 'session' && action.scope !== 'session-and-default' && action.scope !== 'default')
        return;
    if (!token.entry || agent === undefined || !live()
        || window?.sessionId !== agent.id || action.sessionId !== window.sessionId
        || action.generation !== window.generation)
        return;
    const defaultResult = (message, saved) => {
        if (action.scope === 'default') {
            publish(state, 'agent_preset_result', { requestId: action.requestId, message, saved });
        }
        else {
            pushCommandResult(state, message, saved ? 'success' : 'error', true);
        }
    };
    if (presets === undefined) {
        const reason = t('preset.unavailable');
        defaultResult(t(action.scope === 'default' ? 'preset.save_failed' : 'preset.switch_failed', { reason }), false);
        return;
    }
    // SubmitLane serializes the switch with exactly the same handoff that
    // accepts text and image prompts. Keep the guard inside the lane as the
    // first prompt may already have been handed to the host while we waited.
    let feedback = '';
    token.entry.submitLane.enqueue(live, async () => {
        const rows = await presets.list();
        if (!live())
            return;
        const row = rows.find(candidate => candidate.id === action.preset);
        if (row === undefined)
            throw new Error(t('preset.missing', { id: action.preset }));
        if (row.broken !== undefined)
            throw new Error(diagnosticText(row.broken));
        const name = presetText(row).name;
        if (action.scope !== 'default') {
            if (started(ctx, agent))
                throw new Error(t('preset.started'));
            const decision = inspectLeave(ctx, state, 'preset', agent.id, action.values);
            if (decision.kind === 'block')
                throw new Error(decision.hint);
            await presets.select(agent, row.id);
            feedback = t('preset.switched', { name });
            void pushAgentPreset(ctx, state, agent);
        }
        if (action.scope !== 'session') {
            await persistDefaultPreset(ctx.settings, presets, row.id);
            feedback = action.scope === 'default'
                ? t('preset.saved', { name }) : t('preset.switched_saved', { name });
            if (live())
                publish(state, 'agent_preset_default', { id: row.id, explicit: row.id, name, canOpen: true });
            void pushAgentPreset(ctx, state, agent);
        }
        if (live())
            defaultResult(feedback, true);
    }, error => {
        if (!live())
            return;
        const reason = diagnosticText(error instanceof Error ? error.message : String(error));
        defaultResult(feedback.length > 0
            ? t('preset.save_failed_after_switch', { feedback, reason })
            : t(action.scope === 'default' ? 'preset.save_failed' : 'preset.switch_failed', { reason }), false);
        void pushAgentPreset(ctx, state, agent);
    });
}
//# sourceMappingURL=agent-preset.js.map