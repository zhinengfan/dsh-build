import { isDeepStrictEqual } from 'node:util';
import { describeProfile, profileOps } from './profile-settings.js';
import { activeModelSelectionOf, currentLiveEntryOf } from '../runtime/state.js';
import { t } from '../i18n.js';
// RC.2 leaves the preference rows mounted when the declaring plugins are off.
const builtins = {
    'session-title': { defaultModel: 'auxiliary', defaultEffort: 'lowest' },
    translation: { defaultModel: 'auxiliary', defaultEffort: 'lowest' },
    'timeline-report': { defaultModel: 'auxiliary', defaultEffort: 'inherit' },
    'auto-review': { defaultModel: 'primary', defaultEffort: 'inherit' },
};
const ids = ['shared', ...Object.keys(builtins)];
function identifier(value) {
    return typeof value === 'string' && !!value.trim() && !/[\p{Cc}\p{Cf}\p{Bidi_Control}\u2028\u2029]/u.test(value);
}
function fixed(value) {
    return !!value && typeof value === 'object' && Object.keys(value).length === 2
        && 'provider' in value && identifier(value.provider) && 'model' in value && identifier(value.model);
}
export function auxiliaryForm(id) {
    if (!ids.includes(id))
        throw new Error(t('profile.invalid'));
    return {
        ns: id === 'shared' ? 'auxiliary-model' : 'auxiliary-model-' + id,
        fields: {
            model: value => fixed(value) || (id === 'shared' ? value === 'automatic' : value === 'primary' || value === 'auxiliary'),
            reasoningEffort: identifier,
        },
    };
}
function routeInfo(directory, source, shared) {
    const target = source === 'auxiliary' ? shared?.route : source === 'automatic' ? directory.automatic : source;
    const route = target === 'primary' ? directory.primary : target ?? undefined;
    const model = route && directory.models.find(item => item.provider === route.provider && item.model === route.model);
    const issue = model ? model.issue : !route || directory.unavailable ? 'unavailable'
        : directory.failures.find(item => item.provider === route.provider)?.issue ?? 'removed';
    return { route, model, issue };
}
function resolve(task, directory, value, shared) {
    const source = value.model ?? task.defaultModel;
    const { route, model, issue } = routeInfo(directory, source, shared);
    const policy = value.reasoningEffort !== undefined ? 'explicit' : task.defaultEffort === 'lowest' ? 'lowest'
        : source === 'auxiliary' ? 'inherit' : 'default';
    if (task.id === 'shared' && task.entry.revision === undefined) {
        return { source, policy, issue: 'unavailable' };
    }
    if (issue || !model)
        return { source, policy, route, issue };
    const effort = value.reasoningEffort ?? (policy === 'inherit' ? shared?.effort : policy === 'lowest' ? model.efforts[0] : undefined);
    if (effort !== undefined && !model.efforts.includes(effort)) {
        if (policy === 'explicit' && task.id !== 'shared')
            return { source, policy, route, effort, issue: 'effort' };
        return { source, policy, route, effort: model.defaultEffort, ignoredEffort: effort };
    }
    return { source, policy, route, effort: effort ?? model.defaultEffort, ignoredEffort: policy === 'inherit' ? shared?.ignoredEffort : undefined };
}
function readTasks(ctx, state) {
    const profile = describeProfile(ctx);
    const service = ctx.get('auxiliaryModel');
    let slots;
    try {
        slots = service?.list();
    }
    catch { /* Registration stays unknown. */ }
    const tasks = ids.map(id => {
        const entry = profile.entry(auxiliaryForm(id));
        const slot = slots?.find(item => item.id === id && item.settingsNs === entry.ns);
        if (!service) {
            entry.access = 'missing';
            entry.reason = t('aux.unavailable');
        }
        else if (!slots && entry.access === 'available') {
            entry.access = 'unknown';
            entry.reason = t('aux.tasks_unknown');
        }
        if (id === 'shared')
            return { id, entry, defaultModel: 'automatic', defaultEffort: 'inherit' };
        const { defaultModel, defaultEffort } = slot ?? builtins[id];
        const task = { id, entry, defaultModel, defaultEffort, registered: slots && !!slot };
        if (!slot)
            return task;
        if (id === 'translation') {
            const { provider } = profile.entry({ ns: 'cot-translation', fields: {
                    provider: value => value === 'llm' || value === 'bing' || value === 'google',
                } }).value;
            task.mode = provider;
            task.enabled = provider === undefined ? undefined : provider === 'llm';
        }
        else if (id === 'timeline-report') {
            task.enabled = profile.entry({ ns: slot.rowId ?? 'timeline-experimental',
                fields: { reportsEnabled: value => typeof value === 'boolean' } }).value.reportsEnabled;
        }
        else if (id === 'auto-review') {
            const session = currentLiveEntryOf(state)?.session;
            const presets = ctx.get('permissionPresets');
            try {
                if (session && presets)
                    task.enabled = presets.current(session) === 'auto';
            }
            catch { /* No evidence for the active preset. */ }
        }
        else {
            task.enabled = true;
        }
        return task;
    });
    return { profile: profile.profile, service, tasks };
}
export function readAuxiliary(ctx, state, groups) {
    const { profile, service, tasks } = readTasks(ctx, state);
    let primary;
    try {
        primary = activeModelSelectionOf(state);
    }
    catch { /* No confirmed primary route. */ }
    const directory = {
        primary: primary && { provider: primary.provider, model: primary.model },
        automatic: null, unavailable: !groups,
        models: (groups ?? []).flatMap(group => group.models.map(item => ({
            provider: group.provider, model: item.id, efforts: item.efforts.map(level => level.id),
            defaultEffort: item.defaultEffort, issue: item.issue,
        }))),
        failures: (groups ?? []).flatMap(group => group.issue ? [{ provider: group.provider, issue: group.issue }] : []),
    };
    if (service && groups) {
        try {
            directory.automatic = service.previewAutomatic(new Map(groups.map(group => [group.provider, group.listed])));
        }
        catch { /* Blocked discovery must not become a primary-model fallback. */ }
    }
    const sharedTask = tasks[0];
    const shared = resolve(sharedTask, directory, sharedTask.entry.value);
    const rows = tasks.map(task => {
        const actual = resolve(task, directory, task.entry.value, shared);
        const modes = task.id === 'shared' ? [null, 'automatic'] : [null, 'primary', 'auxiliary'];
        const sources = modes.map(model => {
            const source = model ?? task.entry.base.model ?? task.defaultModel;
            const info = routeInfo(directory, source, shared);
            return { model, source, route: info.route, issue: info.issue };
        });
        return { ...task, actual, sources };
    });
    return { profile, ...directory, rows };
}
export function previewAuxiliary(view, id, draft) {
    const row = view.rows.find(item => item.id === id);
    if (!row || !draft || typeof draft !== 'object' || !Object.hasOwn(draft, 'model')
        || !Object.hasOwn(draft, 'reasoningEffort') || Object.keys(draft).length !== 2)
        throw new Error(t('profile.invalid'));
    const { entry } = row;
    if (entry.access !== 'available')
        throw new Error(entry.reason ?? t('profile.no_field', { field: entry.ns }));
    const ops = profileOps(auxiliaryForm(row.id), entry, draft);
    if (!ops.length)
        throw new Error(t('profile.unchanged'));
    const value = {
        model: draft.model ?? entry.base.model,
        reasoningEffort: draft.reasoningEffort ?? entry.base.reasoningEffort,
    };
    const next = resolve(row, view, value, view.rows[0].actual);
    if (next.issue || (draft.reasoningEffort !== null && next.ignoredEffort)) {
        throw new Error(next.issue === 'effort' || next.ignoredEffort ? t('aux.effort_invalid')
            : next.issue === 'removed' ? t('aux.removed') : next.issue === 'unauthorized' ? t('model.unauthorized') : t('aux.unknown_route'));
    }
    const affected = view.rows.flatMap(task => {
        if (task.id === 'shared')
            return [];
        if (id !== 'shared' && task.id !== id)
            return [];
        if (id === 'shared' && task.actual.source !== 'auxiliary')
            return [];
        if (id === 'shared' && isDeepStrictEqual(row.actual.source, next.source) && task.actual.policy !== 'inherit')
            return [];
        const after = id === 'shared' ? resolve(task, view, task.entry.value, next) : next;
        if (after.issue === 'effort') {
            throw new Error(task.id + ' · ' + after.effort + ' · ' + t('aux.effort_invalid'));
        }
        return [{ id: task.id, registered: task.registered, enabled: task.enabled, before: task.actual, after }];
    });
    const crosses = (before, after) => before.route?.provider !== after.route?.provider || view.primary?.provider !== after.route?.provider;
    return { id: row.id, draft, next, affected, crossProvider: crosses(row.actual, next)
            || affected.some(task => crosses(task.before, task.after)) };
}
//# sourceMappingURL=auxiliary-model.js.map