import { RESYNC_CONTROL_SEQ } from '../types.js';
import { liveResumeSnapshot } from './resume-picker-runtime.js';
import { createOrResumeAgent } from './session-startup.js';
import { switchIntoSession } from './session-transition.js';
import { currentLiveEntryOf } from './state.js';
import { acceptsNativeAction, pushControlNew } from './window-control.js';
import { checkDirectories, WorkspaceHost } from './workspace.js';
const panels = new WeakMap();
const details = new WeakMap();
let nextSnapshotId = 0;
export function releaseWorkspace(state) {
    panels.delete(state);
    details.delete(state);
}
function publish(state, kind, payload) {
    pushControlNew(state, { seq: RESYNC_CONTROL_SEQ, kind, payload: payload, control: true });
}
export async function openWorkspace(ctx, state, from) {
    const entry = currentLiveEntryOf(state);
    const window = state.deliveredWindow;
    if (!entry || !window || entry.sessionId !== window.sessionId
        || state.sideParent || state.disposed || state.inputStopped)
        return;
    const panel = {
        from,
        ownsView: () => panels.get(state) === panel && !state.disposed && window === state.deliveredWindow
            && entry === currentLiveEntryOf(state) && entry.instance === window.instance,
        snapshotId: ++nextSnapshotId, revision: 0, scopeRevision: 0, selectedId: '',
    };
    panels.set(state, panel);
    const host = new WorkspaceHost(ctx, state, { sessionId: from?.sessionId });
    const review = await host.listWorkspaces();
    if (!panel.ownsView() || state.inputStopped || (from && !ownsDetail(state, from))) {
        if (panels.get(state) === panel)
            panels.delete(state);
        return;
    }
    panel.review = review;
    panel.selectedId = review.actual.id;
    presentWorkspace(state, panel);
}
function presentWorkspace(state, panel) {
    const { from, review } = panel;
    publish(state, 'workspace_panel', {
        scope: 'open', snapshotId: panel.snapshotId, revision: 0, scopeRevision: 0, ...review,
        ...(from && { resume: {
                snapshotId: from.snapshotId, revision: from.revision,
                scopeRevision: from.values.scopeRevision, requestId: from.requestId,
            } }),
    });
}
function ownsDetail(state, action) {
    const life = liveResumeSnapshot(state);
    return details.get(state) === action && !!life && life.snapshotId === action.snapshotId
        && life.revision === action.revision && life.lastRows.some(row => row.sessionId === action.sessionId);
}
async function sessionDetail(ctx, state, action) {
    const life = liveResumeSnapshot(state);
    const row = life?.lastRows.find(row => row.sessionId === action.sessionId);
    if (!life || !row || !action.requestId || life.snapshotId !== action.snapshotId
        || life.revision !== action.revision || !Number.isSafeInteger(action.values?.scopeRevision)
        || action.values.scopeRevision < 0)
        return;
    const previous = details.get(state);
    if (action.scope === 'open' && (previous?.requestId !== action.requestId
        || previous.sessionId !== action.sessionId || previous.snapshotId !== action.snapshotId
        || previous.values.scopeRevision !== action.values.scopeRevision))
        return;
    const active = panels.get(state);
    if (action.scope === 'open' && active?.review && active.ownsView()
        && active.from?.requestId === action.requestId && active.from.revision === action.revision) {
        // Help can cover the detail before the first read returns. Reuse that
        // open token so another press cannot replace an already visible draft.
        if (active.revision === 0)
            presentWorkspace(state, active);
        return;
    }
    details.set(state, action);
    if (action.scope === 'open')
        return openWorkspace(ctx, state, action);
    const session = await new WorkspaceHost(ctx, state).describeSession(row.sessionId, row.cwd, life.actionReads.signal);
    if (ownsDetail(state, action))
        publish(state, 'resume_workspace', {
            requestId: action.requestId, snapshotId: action.snapshotId, revision: action.revision,
            scopeRevision: action.values.scopeRevision, session,
        });
}
export async function runWorkspaceAction(ctx, config, state, logger, action) {
    if (state.sideParent || !acceptsNativeAction(state, action))
        return;
    if (action.type === 'resume-workspace') {
        if (!state.inputStopped)
            await sessionDetail(ctx, state, action);
        return;
    }
    const panel = panels.get(state);
    const { scope, revision, rowId, snapshotId, values } = action;
    if (!panel?.ownsView() || !panel.review || snapshotId !== panel.snapshotId
        || !Number.isSafeInteger(revision) || revision <= panel.revision || !values)
        return;
    const { scopeRevision, paths } = values;
    if (scope === 'close') {
        // Esc may close the old row while the next workspace is still loading.
        if (scopeRevision !== panel.scopeRevision)
            return;
        panels.delete(state);
        if (!state.inputStopped && panel.from && ownsDetail(state, panel.from)) {
            await sessionDetail(ctx, state, { ...panel.from, scope: 'describe' });
        }
        return;
    }
    const selecting = rowId !== panel.selectedId;
    if (scopeRevision !== panel.scopeRevision + Number(selecting) || (selecting && scope !== 'read'))
        return;
    const missing = selecting && !panel.review.choices.some(choice => choice.id === rowId);
    const before = panel.review.actual;
    const preview = panel.preview;
    panel.preview = undefined;
    panel.revision = revision;
    panel.scopeRevision = scopeRevision;
    panel.selectedId = rowId;
    const current = () => panel.ownsView() && panel.revision === revision && !state.inputStopped;
    const host = new WorkspaceHost(ctx, state, { current, sessionId: panel.from?.sessionId });
    const reply = (status, review, draft, canSave = false) => {
        if (!panel.ownsView() || panel.revision !== revision)
            return;
        if (state.inputStopped && scope !== 'save') {
            status = scope === 'create' ? 'createFailed' : 'unavailable';
            review = draft = undefined;
            canSave = false;
        }
        if (scope === 'read' && !review)
            panel.selectedId = before.id;
        if (review) {
            panel.review = review;
            panel.selectedId = review.actual.id;
            if (canSave && draft)
                panel.preview = { revision, next: draft };
        }
        publish(state, 'workspace_panel', { snapshotId, scope, scopeRevision, revision, status, ...review, draft, canSave });
    };
    if (state.inputStopped || missing)
        return reply(scope === 'create' ? 'createFailed' : 'unavailable');
    try {
        if (scope === 'read') {
            return reply('read', await host.listWorkspaces(rowId || undefined));
        }
        if (rowId !== before.id || !rowId)
            return reply('unavailable');
        if (scope === 'create') {
            const source = currentLiveEntryOf(state);
            const window = state.deliveredWindow;
            // switchIntoSession detaches the source view while it owns the lock.
            const creator = new WorkspaceHost(ctx, state, {
                create: cwd => createOrResumeAgent(ctx, config, logger, undefined, cwd),
                current: () => panels.get(state) === panel && panel.revision === revision
                    && state.deliveredWindow === window && !!source && state.liveSessions?.get(source.sessionId) === source,
            });
            const receipt = await switchIntoSession(ctx, config, state, logger, undefined, () => creator.createIn(rowId), action.values);
            if (!receipt)
                reply('createFailed');
            return;
        }
        if (scope === 'save') {
            if (!preview || values.previewRevision !== preview.revision)
                return reply('unavailable');
            const result = await host.saveResources(rowId, before, preview.next);
            if (result.status !== 'conflict')
                return reply(result.status, result.review);
            const checked = await checkDirectories(result.review.actual, preview.next.map(dir => dir.path));
            return reply('conflict', result.review, checked.directories, !checked.issue && !result.review.actual.unavailableReason);
        }
        if (!Array.isArray(paths) || !paths.every(path => typeof path === 'string'))
            return reply('unavailable');
        if (scope === 'stage') {
            const checked = await checkDirectories(before, paths);
            return reply(checked.issue ?? 'staged', undefined, checked.issue ? undefined : checked.directories);
        }
        if (scope === 'preview') {
            const review = await host.listWorkspaces(rowId);
            const checked = await checkDirectories(review.actual, paths);
            if (review.actual.revision && !checked.issue && paths.length === review.actual.directories.length
                && paths.every((path, index) => path === review.actual.directories[index]?.path)) {
                return reply('verified', review);
            }
            const changed = before.revision !== review.actual.revision || before.environmentId !== review.actual.environmentId;
            const status = review.actual.unavailableReason ?? checked.issue ?? (changed ? 'conflict' : 'ready');
            return reply(status, review, checked.directories, !review.actual.unavailableReason && !checked.issue);
        }
    }
    catch (error) {
        logger.warn(`[dsh-build-tui] workspace ${scope} unavailable: ${String(error)}`);
        reply(scope === 'save' ? 'unknown' : 'unavailable');
    }
}
//# sourceMappingURL=workspace-panel.js.map