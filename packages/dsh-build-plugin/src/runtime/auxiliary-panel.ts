import { isDeepStrictEqual } from 'node:util';
import type { Context } from '@deepseek-ai/cordis';
import type { saveProfileSettings } from '../actions/config.js';
import { auxiliaryForm, previewAuxiliary, readAuxiliary, type AuxiliaryId, type AuxiliaryView, type Preference } from '../config/auxiliary-model.js';
import { t } from '../i18n.js';
import { settingsFailure, verifyProfileEdit, type ProfileResult } from '../config/profile-settings.js';
import { RESYNC_CONTROL_SEQ, type JsonValue, type TuiAction } from '../types.js';
import { ModelCatalog, waitForModelRead } from './model-catalog.js';
import { deliveryAllowed, deliveryToken } from './session-transition.js';
import type { RuntimeState } from './state.js';
import { pushControlNew } from './window-control.js';

type Action = Extract<TuiAction, { type: `auxiliary-${string}` }>;
type Preview = ReturnType<typeof previewAuxiliary> & { requestId: string };
type Receipt = Pick<ProfileResult<Preference>, 'status' | 'fields' | 'saved' | 'effective' | 'reason'>;
type Groups = Awaited<ReturnType<ModelCatalog['read']>>;

const panels = new WeakMap<RuntimeState, AuxiliaryPanel>();
let sequence = 0;

class AuxiliaryPanel {
  readonly owner;
  readonly snapshotId = ++sequence;
  readonly catalog = new ModelCatalog();
  private readonly refused = new Map<AuxiliaryId, { access: 'denied' | 'missing'; reason?: string }>();
  private groups?: Groups;
  private epoch = 0;
  private revision = 0;
  private view!: AuxiliaryView;
  private preview?: Preview;
  private ready = false;
  private writing = false;
  private reloadCatalog = false;

  constructor(private ctx: Context, private state: RuntimeState) {
    this.owner = deliveryToken(state);
  }

  current(): boolean {
    return panels.get(this.state) === this && deliveryAllowed(this.state, this.owner);
  }

  private publish(extra: object = {}, revision = ++this.revision) {
    if (!this.current()) return;
    pushControlNew(this.state, {
      kind: 'auxiliary_picker', control: true, seq: RESYNC_CONTROL_SEQ,
      payload: { snapshotId: this.snapshotId, revision, ...this.view, ...extra } as unknown as JsonValue,
    });
  }

  private read(groups?: Groups) {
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

  private async load(epoch: number, provider?: string | null) {
    let groups: Groups | undefined;
    try {
      groups = await waitForModelRead(this.catalog.read(this.ctx, provider), AbortSignal.timeout(10000));
    } catch {
      if (epoch === this.epoch) this.catalog.close();
    }
    if (!this.current() || epoch !== this.epoch) return;
    const view = this.read(groups);
    // describe() can itself synchronously emit document-updated.
    if (!this.current() || epoch !== this.epoch) return;
    this.groups = groups;
    return view;
  }

  async refresh(provider?: string | null) {
    if (!this.current() || !this.view) return;
    if (this.writing) {
      // The host can notify before mutate resolves. The readback owns that settlement.
      this.reloadCatalog ||= provider !== null;
      return;
    }
    this.preview = undefined;
    this.ready = false;
    const epoch = ++this.epoch;
    const view = await this.load(epoch, provider);
    if (!view || this.epoch !== epoch || !this.current()) return;
    this.view = view;
    this.ready = true;
    this.publish();
  }

  private receipt(requestId: string, id: string, receipt: Partial<Receipt>, pending = false) {
    const { status, fields, saved, effective, reason } = receipt;
    this.publish({ requestId, result: { id, status, fields, saved, effective, reason, pending } });
  }

  async handle(action: Action, save: typeof saveProfileSettings) {
    if (action.snapshotId !== this.snapshotId || !this.current()) return;
    if (action.type === 'auxiliary-close') {
      this.close();
      return;
    }
    if (this.writing) return;
    if (action.type === 'auxiliary-refresh') {
      this.refused.clear();
      return this.refresh();
    }
    if (!('revision' in action) || !this.ready || !action.requestId) return;
    if (action.revision !== this.revision) {
      // Esc can dismiss a preview while its reply is in transit. Resync the
      // older reader without advancing or invalidating a newer confirmation.
      if (action.type === 'auxiliary-preview' && action.revision < this.revision) this.publish({}, this.revision);
      return;
    }
    const { requestId } = action;
    if (action.type === 'auxiliary-preview') {
      this.preview = undefined;
      try {
        const review = previewAuxiliary(this.view, action.rowId, structuredClone(action.values));
        this.preview = { ...review, requestId };
        this.publish({ preview: this.preview, requestId });
      } catch (error) {
        const row = this.view.rows.find(item => item.id === action.rowId);
        this.publish({ requestId, result: { id: action.rowId, previewOnly: true,
          status: row && row.entry.access !== 'available' ? row.entry.access : 'unknown',
          reason: settingsFailure(error).reason,
        } });
      }
      return;
    }
    const review = this.preview;
    if (!review || requestId !== review.requestId) return;
    // Consume the exact preview before any await. A confirmation carries no replacement values.
    this.preview = undefined;
    this.ready = false;
    const epoch = ++this.epoch;
    const fresh = await this.load(epoch);
    if (!fresh || this.epoch !== epoch || !this.current()) return;
    const { id, draft } = review;
    const reviewed = this.view.rows.find(row => row.id === id)!.entry;
    if (!isDeepStrictEqual(fresh, this.view)) {
      const catalogLost = fresh.unavailable && !this.view.unavailable;
      this.view = fresh;
      this.ready = true;
      const entry = fresh.rows.find(row => row.id === id)!.entry;
      this.receipt(requestId, id, catalogLost
        ? { status: 'unknown', reason: t('aux.catalog_unavailable') }
        : { status: entry.access === 'available' ? 'conflict' : entry.access, reason: entry.reason });
      return;
    }
    this.writing = true;
    const result = await save(this.ctx, auxiliaryForm(id), reviewed, draft, {
      allowed: () => this.current() && this.epoch === epoch,
      onPending: result => {
        if (!this.current()) return;
        this.view = this.read(this.groups);
        this.receipt(requestId, id, result, true);
      },
    });
    if (!this.current()) return;
    if (result.status === 'denied' || (result.status === 'missing' && result.current.access === 'available')) {
      this.refused.set(id, {
        access: result.status,
        reason: result.reason && result.fields.join(', ') + ' · ' + result.reason,
      });
    }
    this.view = this.read(this.groups);
    this.writing = false;
    this.ready = true;
    const visible = this.view.rows.find(row => row.id === id)!.entry;
    if (result.status === 'saved' && !isDeepStrictEqual(visible, result.current)) {
      this.receipt(requestId, id, {
        status: visible.access === 'available' ? 'conflict' : visible.access,
        reason: visible.reason, fields: result.fields, saved: result.saved,
        effective: visible.profile === reviewed.profile && verifyProfileEdit(visible, draft).effective,
      });
    } else {
      this.receipt(requestId, id, result);
    }
    if (this.reloadCatalog) {
      this.reloadCatalog = false;
      await this.refresh();
    }
  }

  close() {
    if (panels.get(this.state) !== this) return;
    panels.delete(this.state);
    this.catalog.close();
  }
}

export function openAuxiliaryPanel(ctx: Context, state: RuntimeState) {
  if (state.sideParent || state.disposed || state.inputStopped) return;
  panels.get(state)?.close();
  const panel = new AuxiliaryPanel(ctx, state);
  panels.set(state, panel);
  panel.open();
}

export function refreshAuxiliaryPanel(state: RuntimeState, provider?: string | null) {
  void panels.get(state)?.refresh(provider);
}

export function closeAuxiliaryPanel(state: RuntimeState, entry: ReturnType<typeof deliveryToken>['entry']) {
  const panel = panels.get(state);
  if (panel?.owner.entry === entry) panel.close();
}

export function handleAuxiliaryAction(state: RuntimeState, action: Action, save: typeof saveProfileSettings) {
  if (!state.sideParent && !state.inputStopped) void panels.get(state)?.handle(action, save);
}
