import { isDeepStrictEqual } from 'node:util';
import type { Context } from '@deepseek-ai/cordis';
import { saveProfileSettings } from '../actions/config.js';
import { describeProfile, profileOps, settingsFailure, verifyProfileEdit,
  type ProfileEntry, type ProfileForm } from '../config/profile-settings.js';
import { t } from '../i18n.js';
import type { JsonValue, TuiAction } from '../types.js';

type Preference = { defaultEnabled: boolean };
type Entry = ProfileEntry<Preference>;
const form: ProfileForm<Preference> = {
  ns: 'agent-team',
  fields: { defaultEnabled: value => typeof value === 'boolean' },
};

type Stage = 'idle' | 'changing' | 'saving' | 'changed' | 'conflict' | 'current-only'
  | 'root-failed' | 'unconfirmed' | 'stale' | 'failed' | 'unknown' | 'saved' | 'overridden';
type Action = Extract<TuiAction, { type: 'team-mode' }>;
interface Root {
  /** Undefined once the root, its window or its projection can no longer be verified. */
  read(): boolean | undefined;
  set(enabled: boolean): Promise<void>;
}

// These are explicit local storage rejections. A timeout, a missing response or
// a generic exception cannot prove that the profile write did not commit.
const storageFailures = new Set(['ENOSPC', 'EDQUOT', 'EIO', 'EAGAIN', 'EBUSY', 'EMFILE', 'ENFILE', 'EFBIG']);

/** One root instance owns the receipt and the outstanding write across window rebinds. */
export class TeamMode {
  private entry!: Entry;
  private revision = 0;
  private stage: Stage = 'idle';
  private target?: boolean;
  private detail?: string;
  private refused?: Entry;
  private publish?: () => void;

  constructor(private readonly ctx: Context) {}

  get saving(): boolean {
    return this.stage === 'changing' || this.stage === 'saving';
  }

  private read(): Entry {
    const entry = describeProfile(this.ctx).entry(form);
    if (entry.access === 'available' && this.refused?.profile === entry.profile
        && this.refused.revision === entry.revision) return this.refused;
    return entry;
  }

  bind(publish: () => void): () => void {
    this.publish = publish;
    const reload = () => {
      if (this.publish !== publish || this.saving) return;
      const next = this.read();
      if (isDeepStrictEqual(this.entry, next)) return;
      this.entry = next;
      this.revision++;
      if (this.stage === 'failed' || this.stage === 'conflict') {
        this.stage = next.access === 'available' ? 'conflict' : 'current-only';
      } else if (this.stage !== 'changed') {
        this.stage = 'idle';
        this.target = undefined;
      }
      this.detail = undefined;
      publish();
    };
    // describe() itself can synchronously announce the new document.
    const dispose = this.ctx?.on?.('settings/document-updated', ns => {
      if (ns === form.ns) queueMicrotask(reload);
    });
    if (!this.entry) {
      this.entry = this.read();
      this.revision++;
    } else reload();
    return () => {
      dispose?.();
      if (this.publish === publish) this.publish = undefined;
    };
  }

  snapshot(enabled: boolean): JsonValue {
    const { profile, access, reason, value } = this.entry;
    // A later mode change supersedes this receipt even if the root eventually
    // returns to the same value. An old retry must never become valid again.
    if (!this.saving && this.target !== undefined && this.target !== enabled
        && this.stage !== 'root-failed' && this.stage !== 'changed' && this.stage !== 'stale') {
      this.stage = 'stale';
      this.detail = undefined;
      this.revision++;
    }
    return {
      revision: this.revision, profile, access, stage: this.stage,
      ...(value.defaultEnabled !== undefined && { defaultEnabled: value.defaultEnabled }),
      ...(this.target !== undefined && { target: this.target }),
      ...(this.detail && { detail: this.detail }),
      ...(access !== 'available' && { reason: reason ?? t(access === 'missing' ? 'team.missing' : 'profile.unknown') }),
    };
  }

  private report(stage: Stage, detail?: string): void {
    this.stage = stage;
    this.detail = detail;
    this.revision++;
    this.publish?.();
  }

  async apply(action: Action, root: Root): Promise<void> {
    const { scope, revision } = action;
    if (this.saving || revision !== this.revision || !this.entry) return;
    const onlyDefault = scope === 'retry-default' || scope === 'confirm-default';
    if (onlyDefault) {
      if (this.stage !== (scope === 'retry-default' ? 'failed' : 'conflict')
          || this.entry.access !== 'available' || this.target === undefined) return;
    } else if (scope !== 'enable' && scope !== 'disable') return;
    const target = onlyDefault ? this.target! : scope === 'enable';
    const before = this.entry;
    const current = this.read();
    this.target = target;
    if (root.read() !== (onlyDefault ? target : !target)) return this.report('stale');
    if (!isDeepStrictEqual(before, current)) {
      this.entry = current;
      return this.report(!onlyDefault ? 'changed' : current.access === 'available' ? 'conflict' : 'current-only');
    }
    if (!onlyDefault) {
      this.report('changing');
      if (root.read() !== !target) return this.report('stale');
      try {
        await root.set(target);
      } catch (error) {
        const active = root.read();
        return this.report(active === target ? 'unconfirmed' : active === undefined ? 'stale' : 'root-failed',
          settingsFailure(error).reason);
      }
      if (root.read() !== target) return this.report('stale');
      if (before.access !== 'available') return this.report('current-only');
    }

    this.report('saving');
    const edit = { defaultEnabled: target };
    const allowed = () => root.read() === target;
    if (!allowed()) return this.report('stale');
    const next = this.read();
    if (!isDeepStrictEqual(before, next)) {
      this.entry = next;
      return this.report(next.access === 'available' ? 'conflict' : 'current-only');
    }
    const { saved, effective } = verifyProfileEdit(next, edit);
    if (saved || !profileOps(form, next, edit).length) {
      return this.report(!saved ? 'unknown' : effective ? 'saved' : 'overridden');
    }
    const result = await saveProfileSettings(this.ctx, form, before, edit, {
      allowed,
      onPending: progress => this.report('saving', progress.reason),
    });
    this.entry = result.current;
    if (result.status === 'denied' || result.status === 'missing') {
      this.entry = this.refused = { ...result.current, access: result.status, reason: result.reason };
      return this.report('current-only');
    }
    if (result.status === 'conflict') {
      return this.report(!allowed() ? 'stale' : this.entry.access === 'available' ? 'conflict' : 'current-only');
    }
    if (result.status === 'saved') return this.report(result.effective ? 'saved' : 'overridden');
    const failed = storageFailures.has(result.code ?? '') && !result.saved
      && isDeepStrictEqual(before, result.current) && allowed();
    this.report(failed ? 'failed' : 'unknown', result.reason);
  }
}
