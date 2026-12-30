import { inWindowLocale, t } from '../i18n.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { currentDefault, issueMessage, ModelCatalog, modelIssue, readSelectableRoute, resolveRouteInfo } from './model-catalog.js';
import { commandExitDrafts } from './command-attachments.js';
import { deliveryAllowed, deliveryToken } from './session-transition.js';
import { activeModelSelectionOf, currentLiveEntryOf, sameModelSelection } from './state.js';
import { pushControlNew } from './window-control.js';
import { closeAuxiliaryPanel, refreshAuxiliaryPanel } from './auxiliary-panel.js';
const panels = new WeakMap();
const details = new WeakMap();
function selections(ctx, state) {
    return {
        current: activeModelSelectionOf(state),
        ...(state.sideParent ? { sessionOnly: true } : { saved: currentDefault(ctx) }),
    };
}
function event(payload) {
    return { seq: RESYNC_CONTROL_SEQ, kind: 'model_picker', control: true, payload: payload };
}
export function closeModelPanel(state, snapshotId) {
    const panel = panels.get(state);
    if (!panel || (snapshotId !== undefined && panel.snapshotId !== snapshotId))
        return;
    panels.delete(state);
    panel.pick?.abort();
    panel.catalog.close();
}
function openPanel(state, visible) {
    closeModelPanel(state);
    const entry = currentLiveEntryOf(state);
    const panel = {
        imageOnly: !!entry && commandExitDrafts(entry.session)?.imageOnly === true,
        snapshotId: ++state.modelCatalogRevision, owner: deliveryToken(state), catalog: new ModelCatalog(), visible,
    };
    panels.set(state, panel);
    return panel;
}
export function ownsModelPanel(state, snapshotId) {
    const panel = panels.get(state);
    return panel?.snapshotId === snapshotId && deliveryAllowed(state, panel.owner);
}
export function beginModelPick(state, snapshotId) {
    const panel = panels.get(state);
    if (!panel || !ownsModelPanel(state, snapshotId))
        return undefined;
    panel.pick?.abort();
    panel.pick = new AbortController();
    return panel.pick.signal;
}
async function readPanel(ctx, state, panel, provider) {
    const revision = state.modelCatalogRevision;
    let groups = [];
    let issue;
    try {
        groups = await panel.catalog.read(ctx, provider);
    }
    catch (error) {
        issue = modelIssue(error);
        panel.catalog.close();
    }
    if (revision !== state.modelCatalogRevision || !ownsModelPanel(state, panel.snapshotId))
        return;
    const models = groups.flatMap(group => group.models);
    const failures = groups.flatMap(group => group.issue ? [{ provider: group.provider, issue: group.issue }] : []);
    const projection = panel.visible;
    const selection = selections(ctx, state);
    const failure = issue ?? failures.find(f => f.provider === selection.current?.provider)?.issue ?? failures[0]?.issue;
    if (!projection && !models.length && !selection.current && !selection.saved) {
        closeModelPanel(state, panel.snapshotId);
        return {
            seq: RESYNC_CONTROL_SEQ, kind: 'command_result', control: true,
            payload: { text: !ctx.get('llm') ? t('model.unavailable') : failure ? issueMessage(failure, '') : t('model.catalog_empty'), outcome: failure ? 'error' : 'warning' },
        };
    }
    panel.visible = true;
    return event({ stage: 'flat', snapshotId: panel.snapshotId, revision, projection, models, failures, issue, imageOnly: panel.imageOnly, ...selection });
}
export function buildModelPickerFlatEvent(ctx, state) {
    const entry = currentLiveEntryOf(state);
    if (entry)
        entry.modelSelectionIntent++;
    return readPanel(ctx, state, openPanel(state, false));
}
export function showEfforts(ctx, state, route) {
    const snapshotId = route.requestId ? route.snapshotId : openPanel(state, true).snapshotId;
    pushControlNew(state, event({ stage: 'reasoning', ...route, snapshotId, revision: state.modelCatalogRevision,
        ...selections(ctx, state) }));
}
export function pushModelPickerResult(state, result) {
    pushControlNew(state, event(result));
}
/** A selection-only update (null) reuses the open panel's provider reads. */
export function refreshModelPanel(ctx, state, provider) {
    const panel = panels.get(state);
    if (!panel || !ownsModelPanel(state, panel.snapshotId))
        return;
    const revision = ++state.modelCatalogRevision;
    panel.pick?.abort();
    void readPanel(ctx, state, panel, provider).then(frame => {
        if (!frame || revision !== state.modelCatalogRevision || !deliveryAllowed(state, panel.owner))
            return;
        // An empty first read closes its own panel and delivers a command result.
        if (frame.kind === 'model_picker' && panels.get(state) !== panel)
            return;
        pushControlNew(state, frame);
    });
}
function publishDetail(state, selection, capability) {
    pushControlNew(state, {
        seq: RESYNC_CONTROL_SEQ, kind: 'model_detail', control: true,
        payload: { ...selection, capability, revision: state.modelCatalogRevision },
    });
}
export async function pushModelDetail(ctx, state, provider, model, known) {
    const selected = activeModelSelectionOf(state);
    if (selected?.provider !== provider || selected.model !== model)
        return;
    return updateDetail(state, selected, known ?? (async (signal) => (await resolveRouteInfo(ctx, provider, model, signal)).capability));
}
async function updateDetail(state, selected, source) {
    const owner = deliveryToken(state);
    details.get(state)?.abort();
    const read = new AbortController();
    details.set(state, read);
    const capability = typeof source === 'string' ? source : await source(read.signal).catch(() => 'unknown');
    // Initial detail can complete while the newly published window still has its input lock.
    if (!read.signal.aborted && !state.disposed && owner.entry === currentLiveEntryOf(state)
        && owner.window === state.deliveredWindow && owner.ownerWindow === state.sideParent?.deliveredWindow
        && owner.generation === state.transitionCoordinator.generation && sameModelSelection(activeModelSelectionOf(state), selected)) {
        publishDetail(state, selected, capability);
    }
}
/** Only a user command can open a picker. Notifications refresh the exact bound view. */
export function watchModelCatalog(ctx, state) {
    const entry = currentLiveEntryOf(state);
    let live = true;
    const changed = (provider) => inWindowLocale(state, () => {
        if (!live || state.disposed || !entry || currentLiveEntryOf(state) !== entry)
            return;
        refreshAuxiliaryPanel(state, provider);
        const panel = panels.get(state);
        const catalog = panel && ownsModelPanel(state, panel.snapshotId) ? panel.catalog : undefined;
        if (catalog)
            refreshModelPanel(ctx, state, provider);
        else
            state.modelCatalogRevision++;
        const current = activeModelSelectionOf(state);
        if (current && (provider === undefined || provider === current.provider)) {
            publishDetail(state, current, 'unknown');
            void updateDetail(state, current, async (signal) => {
                const capability = await catalog?.capability(current.provider, current.model);
                if (capability || signal.aborted)
                    return capability ?? 'unknown';
                // The panel was closed or replaced before the provider replied.
                return (await readSelectableRoute(ctx, current.provider, current.model, signal)).capability;
            });
        }
    });
    const adapters = ctx.on('llm/adapters-updated', () => changed());
    const models = ctx.on('llm/models-updated', provider => changed(provider));
    const settings = ctx.on('settings/document-updated', ns => {
        if (!live || !entry || currentLiveEntryOf(state) !== entry)
            return;
        const id = String(ns);
        if (id === 'agent-default-model')
            inWindowLocale(state, () => refreshModelPanel(ctx, state, null));
        if (id.startsWith('auxiliary-model') || id === 'timeline-experimental' || id === 'cot-translation'
            || id === 'agent-default-model' || id.startsWith('llm-'))
            refreshAuxiliaryPanel(state, id.startsWith('llm-') ? undefined : null);
    });
    const auxiliary = ctx.on('auxiliary-model/changed', () => {
        if (live && entry && currentLiveEntryOf(state) === entry)
            refreshAuxiliaryPanel(state);
    });
    return () => {
        if (!live)
            return false;
        live = false;
        closeAuxiliaryPanel(state, entry);
        if (panels.get(state)?.owner.entry === entry)
            closeModelPanel(state);
        if (currentLiveEntryOf(state) === entry) {
            details.get(state)?.abort();
            details.delete(state);
        }
        try {
            adapters?.();
        }
        finally {
            try {
                models?.();
            }
            finally {
                try {
                    settings?.();
                }
                finally {
                    auxiliary?.();
                }
            }
        }
        return true;
    };
}
//# sourceMappingURL=model-panel.js.map