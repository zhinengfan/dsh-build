import { isDeepStrictEqual } from 'node:util';
import { auxiliaryForm, previewAuxiliary, readAuxiliary } from '../config/auxiliary-model.js';
import { t } from '../i18n.js';
import { settingsFailure, verifyProfileEdit } from '../config/profile-settings.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { ModelCatalog, waitForModelRead } from './model-catalog.js';
import { deliveryAllowed, deliveryToken } from './session-transition.js';
import { pushControlNew } from './window-control.js';
const panels = new WeakMap();
let sequence = 0;
class AuxiliaryPanel {
    ctx;
    state;
    owner;
    snapshotId = ++sequence;
    catalog = new ModelCatalog();
    refused = new Map();
    groups;
    epoch = 0;
    revision = 0;
    view;
    preview;
    ready = false;
    writing = false;
    reloadCatalog = false;
    constructor(ctx, state) {
        this.ctx = ctx;
        this.state = state;
        this.owner = deliveryToken(state);
    }
    current() {
        return panels.get(this.state) === this && deliveryAllowed(this.state, this.owner);
    }
    publish(extra = {}, revision = ++this.revision) {
        if (!this.current())
            return;
        pushControlNew(this.state, {
            kind: 'auxiliary_picker', control: true, seq: RESYNC_CONTROL_SEQ,
            payload: { snapshotId: this.snapshotId, revision, ...this.view, ...extra },
        });
    }
    read(groups) {
        const view = readAuxiliary(this.ctx, this.state, groups);
        for (const row of view.rows) {
            const refusal = this.refused.get(row.id);
            if (refusal && row.entry.access === 'available') {
                row.entry.access = refusal.access;
                row.entry.reason = refusal.reason;
            }
        }
        return view;
    }
    open() {
        this.view = this.read();
        this.publish({ open: true, loading: true });
        void this.refresh();
    }
    async load(epoch, provider) {
        let groups;
        try {
            groups = await waitForModelRead(this.catalog.read(this.ctx, provider), AbortSignal.timeout(10000));
        }
        catch {
            if (epoch === this.epoch)
                this.catalog.close();
        }
        if (!this.current() || epoch !== this.epoch)
            return;
        const view = this.read(groups);
        // describe() can itself synchronously emit document-updated.
        if (!this.current() || epoch !== this.epoch)
            return;
        this.groups = groups;
        return view;
    }
    async refresh(provider) {
        if (!this.current() || !this.view)
            return;
        if (this.writing) {
            // The host can notify before mutate resolves. The readback owns that settlement.
            this.reloadCatalog ||= provider !== null;
            return;
        }
        this.preview = undefined;
        this.ready = false;
        const epoch = ++this.epoch;
        const view = await this.load(epoch, provider);
        if (!view || this.epoch !== epoch || !this.current())
            return;
        this.view = view;
        this.ready = true;
        this.publish();
    }
    receipt(requestId, id, receipt, pending = false) {
        const { status, fields, saved, effective, reason } = receipt;
        this.publish({ requestId, result: { id, status, fields, saved, effective, reason, pending } });
    }
    async handle(action, save) {
        if (action.snapshotId !== this.snapshotId || !this.current())
            return;
        if (action.type === 'auxiliary-close') {
            this.close();
            return;
        }
        if (this.writing)
            return;
        if (action.type === 'auxiliary-refresh') {
            this.refused.clear();
            return this.refresh();
        }
        if (!('revision' in action) || !this.ready || !action.requestId)
            return;
        if (action.revision !== this.revision) {
            // Esc can dismiss a preview while its reply is in transit. Resync the
            // older reader without advancing or invalidating a newer confirmation.
            if (action.type === 'auxiliary-preview' && action.revision < this.revision)
                this.publish({}, this.revision);
            return;
        }
        const { requestId } = action;
        if (action.type === 'auxiliary-preview') {
            this.preview = undefined;
            try {
                const review = previewAuxiliary(this.view, action.rowId, structuredClone(action.values));
                this.preview = { ...review, requestId };
                this.publish({ preview: this.preview, requestId });
            }
            catch (error) {
                const row = this.view.rows.find(item => item.id === action.rowId);
                this.publish({ requestId, result: { id: action.rowId, previewOnly: true,
                        status: row && row.entry.access !== 'available' ? row.entry.access : 'unknown',
                        reason: settingsFailure(error).reason,
                    } });
            }
            return;
        }
        const review = this.preview;
        if (!review || requestId !== review.requestId)
            return;
        // Consume the exact preview before any await. A confirmation carries no replacement values.
        this.preview = undefined;
        this.ready = false;
        const epoch = ++this.epoch;
        const fresh = await this.load(epoch);
        if (!fresh || this.epoch !== epoch || !this.current())
            return;
        const { id, draft } = review;
        const reviewed = this.view.rows.find(row => row.id === id).entry;
        if (!isDeepStrictEqual(fresh, this.view)) {
            const catalogLost = fresh.unavailable && !this.view.unavailable;
            this.view = fresh;
            this.ready = true;
            const entry = fresh.rows.find(row => row.id === id).entry;
            this.receipt(requestId, id, catalogLost
                ? { status: 'unknown', reason: t('aux.catalog_unavailable') }
                : { status: entry.access === 'available' ? 'conflict' : entry.access, reason: entry.reason });
            return;
        }
        this.writing = true;
        const result = await save(this.ctx, auxiliaryForm(id), reviewed, draft, {
            allowed: () => this.current() && this.epoch === epoch,
            onPending: result => {
                if (!this.current())
                    return;
                this.view = this.read(this.groups);
                this.receipt(requestId, id, result, true);
            },
        });
        if (!this.current())
            return;
        if (result.status === 'denied' || (result.status === 'missing' && result.current.access === 'available')) {
            this.refused.set(id, {
                access: result.status,
                reason: result.reason && result.fields.join(', ') + ' · ' + result.reason,
            });
        }
        this.view = this.read(this.groups);
        this.writing = false;
        this.ready = true;
        const visible = this.view.rows.find(row => row.id === id).entry;
        if (result.status === 'saved' && !isDeepStrictEqual(visible, result.current)) {
            this.receipt(requestId, id, {
                status: visible.access === 'available' ? 'conflict' : visible.access,
                reason: visible.reason, fields: result.fields, saved: result.saved,
                effective: visible.profile === reviewed.profile && verifyProfileEdit(visible, draft).effective,
            });
        }
        else {
            this.receipt(requestId, id, result);
        }
        if (this.reloadCatalog) {
            this.reloadCatalog = false;
            await this.refresh();
        }
    }
    close() {
        if (panels.get(this.state) !== this)
            return;
        panels.delete(this.state);
        this.catalog.close();
    }
}
export function openAuxiliaryPanel(ctx, state) {
    if (state.sideParent || state.disposed || state.inputStopped)
        return;
    panels.get(state)?.close();
    const panel = new AuxiliaryPanel(ctx, state);
    panels.set(state, panel);
    panel.open();
}
export function refreshAuxiliaryPanel(state, provider) {
    void panels.get(state)?.refresh(provider);
}
export function closeAuxiliaryPanel(state, entry) {
    const panel = panels.get(state);
    if (panel?.owner.entry === entry)
        panel.close();
}
export function handleAuxiliaryAction(state, action, save) {
    if (!state.sideParent && !state.inputStopped)
        void panels.get(state)?.handle(action, save);
}
//# sourceMappingURL=auxiliary-panel.js.map