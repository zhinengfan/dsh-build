import { normalizeThemeSetting } from "../config/theme.js";
import { isDeepStrictEqual } from 'node:util';
import type { Context } from '@deepseek-ai/cordis';
import { normalizeLanguageSection, normalizeStartupModeSection,
  normalizeSessionStartupSection, normalizeJobOutputThrottleSection,
  normalizeDisplaySection, normalizeStatusSection } from '../config/schema.js';
import { LOCKED_DISPLAY_ITEM_IDS } from '../config/display-catalog.js';
import { describeProfile, profileOps, settingsFailure, verifyProfileEdit,
  type ProfileEdit, type ProfileEntry, type ProfileForm, type ProfileResult } from '../config/profile-settings.js';
import { SCOPE_LABELS, type ConfigStore, type ScopeId } from '../config/scopes.js';
import { advanceBaseline, bindSettingsDestination, commitSettings, isSettingsConflict, settingsSurfaceToken, type FieldChange,
  type SettingsPatch, type SettingsSettlement, type UnverifiedWrite } from '../config/settings-commit.js';
import { t } from '../i18n.js';
import { diagnosticText } from '../runtime/model-diagnostics.js';
import { pushConfigSettlement, refreshConfigSurface } from '../pickers.js';
import type { RuntimeState } from '../runtime/state.js';
import { deliveryAllowed, deliveryToken } from '../runtime/session-transition.js';
import { bindDefaultPresetSave } from '../runtime/agent-preset.js';
import type { ConfigSaveField, ConfigSurface, TuiAction } from '../types.js';

const SAVE_ORDER: readonly ScopeId[] = ['user', 'project', 'session'];

// Cordis returns fresh service proxies. The same profile row can outlive both
// the proxy and the panel that submitted its write.
const pendingProfileWrites = new Set<string>();

/** One confirmed edit, one guarded mutation. The caller keeps the draft until readback settles. */
export async function saveProfileSettings<T extends object>(
  ctx: Context, form: ProfileForm<T>, reviewed: ProfileEntry<T>, changes: ProfileEdit<T>,
  options: { allowed?: () => boolean; onPending?: (readback: ProfileResult<T>) => void } = {},
): Promise<ProfileResult<T>> {
  const read = () => describeProfile(ctx).entry(form);
  const edit = structuredClone(changes);
  let fields = Object.keys(form.fields).filter(key => Object.hasOwn(edit, key));
  const result = (current: ProfileEntry<T>, status: ProfileResult<T>['status'], reason?: string): ProfileResult<T> =>
    ({ status, current, fields, reason, ...(current.profile === reviewed.profile
      ? verifyProfileEdit(current, edit) : { saved: false, effective: false }) });
  const before = read();
  if (before.access !== 'available') return result(before, before.access, before.reason);
  if (reviewed.access !== 'available') return result(before, reviewed.access, reviewed.reason);
  if (reviewed.revision === undefined || !isDeepStrictEqual(reviewed, before)) return result(before, 'conflict');
  let timer: ReturnType<typeof setTimeout> | undefined;
  let admitted: string | undefined;
  try {
    const ops = profileOps(form, before, edit);
    if (!ops.length) return result(before, 'unknown', t('profile.unchanged'));
    fields = ops.map(op => op.path[0]!);
    const settings = ctx.get('settings');
    if (!settings?.mutate) return result(before, 'missing');
    if (options.allowed && !options.allowed()) return result(before, 'conflict');
    const profile: { patchPath?: string } | undefined = ctx.get('profileContext');
    const key = JSON.stringify([profile?.patchPath ?? before.profile, form.ns]);
    if (pendingProfileWrites.has(key)) return result(before, 'unknown', t('profile.pending'));
    pendingProfileWrites.add(key);
    admitted = key;
    if (options.onPending) {
      timer = setTimeout(() => options.onPending?.(result(read(), 'unknown', t('profile.pending'))), 5000);
      timer.unref();
    }
    await settings.mutate(form.ns, ops, reviewed.revision);
  } catch (error) {
    const current = read();
    if (isSettingsConflict(error)) return result(current, 'conflict', 'SettingsConflictError');
    const failure = settingsFailure(error);
    return { ...result(current, failure.access, failure.reason), ...(failure.code && { code: failure.code }) };
  } finally {
    clearTimeout(timer);
    if (admitted !== undefined) pendingProfileWrites.delete(admitted);
  }
  const current = read();
  const confirmed = result(current, 'unknown', current.reason);
  if (confirmed.saved) return { ...confirmed, status: 'saved' };
  return confirmed;
}

function scalarSetting(id: string, field: ConfigSaveField, scope: ScopeId): SettingsPatch {
  const value = field.desired;
  switch (id) {
    case "theme": {
      const theme = normalizeThemeSetting(value);
      return theme === undefined ? {} : { theme };
    }
    case 'language': return normalizeLanguageSection(value);
    case 'jobOutputThrottle': return normalizeJobOutputThrottleSection(value);
    case 'startupMode': return scope === 'session' ? {} : normalizeStartupModeSection(value);
    case 'sessionStartup': return scope === 'session' ? {} : normalizeSessionStartupSection(value);
    case 'presentEnabled': return scope === 'user' && typeof value === 'boolean' ? { presentEnabled: value } : {};
    default: return {};
  }
}

function validField(field: ConfigSaveField): boolean {
  return field !== null && typeof field === 'object'
    && Object.hasOwn(field, 'base')
    && (typeof field.desired === 'string' || typeof field.desired === 'boolean');
}

type ScopeSave = {
  scope: ScopeId;
  patch: SettingsPatch;
  baseline: Record<string, unknown>;
  baselines: Map<string, Record<string, unknown>>;
  preset?: { base: string | null; desired: string };
  rejected: boolean;
};

function appearanceSetting(save: ScopeSave, surface: 'display' | 'status', id: string, field: ConfigSaveField): boolean {
  if (!field.base || typeof field.base !== 'object' || Array.isArray(field.base)) return false;
  let key: string;
  if (surface === 'status') {
    const item = normalizeStatusSection({ items: { [id]: field.desired } }).items;
    if (!item) return false;
    save.patch.status = { items: { ...save.patch.status?.items, ...item } };
    key = `status.items.${id}`;
  } else if (id === 'preset') {
    const { preset } = normalizeDisplaySection({ preset: field.desired });
    if (!preset || preset === 'custom') return false;
    save.patch.display = { preset };
    key = 'display.preset';
  } else {
    if (LOCKED_DISPLAY_ITEM_IDS.some(locked => locked === id)) return false;
    const item = normalizeDisplaySection({ overrides: { [id]: field.desired } }).overrides;
    if (!item || save.patch.display?.preset) return false;
    save.patch.display = { overrides: { ...save.patch.display?.overrides, ...item } };
    key = `display.overrides.${id}`;
  }
  save.baselines.set(key, field.base);
  return true;
}

function scopeSave(surface: ConfigSurface, scope: ScopeId, values: Record<string, ConfigSaveField>): ScopeSave {
  const save: ScopeSave = { scope, patch: {}, baseline: {}, baselines: new Map(), rejected: false };
  for (const [id, field] of Object.entries(values)) {
    if (!validField(field)) {
      save.rejected = true;
    } else if (surface !== 'settings') {
      if (!appearanceSetting(save, surface, id, field)) save.rejected = true;
    } else if (id === 'presetDefault' && scope === 'user'
      && typeof field.desired === 'string' && (field.base === null || typeof field.base === 'string')) {
      save.preset = { base: field.base, desired: field.desired };
    } else if (field.base === null || typeof field.base === 'string' || typeof field.base === 'boolean') {
      const entry = Object.entries(scalarSetting(id, field, scope)).find(([, value]) => value !== undefined);
      if (entry === undefined) {
        save.rejected = true;
      } else {
        Object.assign(save.patch, { [entry[0]]: entry[1] });
        save.baseline[entry[0]] = field.base ?? undefined;
      }
    } else {
      save.rejected = true;
    }
  }
  return save;
}

type ConfirmedEdit = {
  request: number; generation: number; destination: string | object; changes: FieldChange[];
};
type EditHistory = {
  confirmed: ConfirmedEdit[];
  unverified: Map<string | object, Map<string, UnverifiedWrite>>;
};
type EditLane = { tail: Promise<void>; stores: WeakMap<ConfigStore, EditHistory> };
const lanes = new WeakMap<RuntimeState, EditLane>();

function settingsTargets(patch: SettingsPatch): Record<string, string | boolean> {
  const { display, status, ...scalar } = patch;
  return {
    ...scalar,
    ...display?.overrides,
    ...status?.items,
    ...(display?.preset !== undefined && { preset: display.preset }),
  };
}

export function handleConfigSave(ctx: Context, state: RuntimeState, action: Extract<TuiAction, { type: 'config-save' }>): void {
  const token = settingsSurfaceToken(state, action);
  const origin = { sessionId: action.sessionId, generation: action.generation };
  if (token === null) {
    const visible = deliveryToken(state);
    if (visible.generation !== action.generation || visible.identity?.sessionId !== action.sessionId || !deliveryAllowed(state, visible)) {
      pushConfigSettlement(state, origin, { requestId: action.requestId, saved: {}, pending: false,
        text: t('settings.source_closed'), outcome: 'error' });
    }
    return;
  }
  const saved: Partial<Record<ScopeId, Record<string, string | boolean>>> = {};
  const unverified: Partial<Record<ScopeId, Record<string, string | boolean>>> = {};
  type Failure = { scope: ScopeId } & (
    | { kind: 'unconfirmed'; reason?: unknown }
    | { kind: 'failed'; error: unknown }
  );
  const failures: Failure[] = [];
  const reply = (pending: boolean, extra?: Failure) => {
    const results = extra ? [...failures, extra] : failures;
    const scopes = Object.keys(saved).filter((scope): scope is ScopeId => SAVE_ORDER.some(id => id === scope));
    const success = scopes.map(scope => SCOPE_LABELS[scope]).join(' · ');
    const describe = (error: unknown) => diagnosticText(error instanceof Error ? error.message : String(error));
    const shortReason = (error: unknown) => {
      if (error && typeof error === 'object' && 'code' in error && typeof error.code === 'string') {
        return diagnosticText(error.code);
      }
      return describe(error);
    };
    const partial = (reason: string) => success ? t('settings.partial_short', { reason }) : reason;
    const receipts = results.map(failure => {
      const scope = SCOPE_LABELS[failure.scope];
      if (failure.kind === 'unconfirmed') {
        const reason = failure.reason === undefined ? undefined : shortReason(failure.reason);
        const single = reason === undefined
          ? t('settings.unconfirmed')
          : t('settings.unconfirmed_short', { reason });
        const compact = success
          ? t('settings.partial_unconfirmed_short', { detail: reason ? ` ${reason}` : '' })
          : single;
        return failure.reason === undefined
          ? { text: t('settings.unconfirmed_scope', { scope }), compact }
          : {
            text: t('settings.unconfirmed_scope_reason', { scope, reason: describe(failure.reason) }),
            compact,
          };
      }
      if (isSettingsConflict(failure.error)) {
        return { text: t('settings.conflict_scope', { scope }), compact: partial(t('settings.conflict')) };
      }
      return {
        text: t('settings.failed_scope', { scope, error: describe(failure.error) }),
        compact: partial(t('settings.failed_short', { reason: shortReason(failure.error) })),
      };
    });
    const messages = receipts.map(receipt => receipt.text);
    if (success) messages.unshift(t('settings.saved_scope', { scope: success }));
    if (messages.length === 0) {
      messages.push(t('settings.invalid_value'));
    }
    const compact = receipts[0]?.compact;
    let refreshFailed = false;
    if (!pending) {
      try { refreshConfigSurface(state, action.scope); }
      catch (error) {
        messages.push(t('settings.refresh_failed', { reason: describe(error) }));
        refreshFailed = true;
      }
    }
    pushConfigSettlement(state, origin, {
      requestId: action.requestId, saved: { ...saved }, pending,
      ...(Object.keys(unverified).length !== 0 && { unverified: { ...unverified } }),
      text: messages.join(' · '),
      ...(compact !== undefined && { compact }),
      outcome: !refreshFailed && results.length === 0 && success ? 'success' : (pending || success ? 'warning' : 'error'),
      ...(pending && extra && { waitingScope: extra.scope }),
    });
  };
  if (action.scope !== 'settings' && action.scope !== 'display' && action.scope !== 'status') return;
  const store = token.entry?.configStore;
  if (!store) {
    reply(false, { kind: 'failed', scope: state.settingsScope, error: t('settings.invalid_value') });
    return;
  }
  const lane = lanes.get(state) ?? { tail: Promise.resolve(), stores: new WeakMap<ConfigStore, EditHistory>() };
  lanes.set(state, lane);
  const history = lane.stores.get(store) ?? { confirmed: [], unverified: new Map<string | object, Map<string, UnverifiedWrite>>() };
  lane.stores.set(store, history);
  const request = Number(action.requestId);
  const saves = SAVE_ORDER.flatMap(scope => {
    const submission = action.values?.[scope];
    const fields = submission?.fields;
    if (!fields || typeof fields !== 'object' || Array.isArray(fields)) return [];
    const first = submission.pendingFrom;
    if (first !== undefined && (!Number.isSafeInteger(first) || first < 1 || first >= request)) {
      failures.push({ kind: 'failed', scope, error: t('settings.invalid_value') });
      return [];
    }
    const save = scopeSave(action.scope, scope, fields);
    try {
      const destination = bindSettingsDestination(store, scope);
      const persistPreset = save.preset && bindDefaultPresetSave(ctx, state);
      return [{ ...save, destination, persistPreset, pendingFrom: submission.pendingFrom }];
    } catch (error) {
      failures.push({ kind: 'failed', scope, error });
      return [];
    }
  });
  const session = saves.find(save => save.scope === 'session');
  const preserveSession = new Set(session ? [...Object.keys(session.baseline), ...session.baselines.keys()] : []);
  let timedOut = false;
  const markUnknown = (scope: ScopeId) => {
    timedOut = true;
    if (!failures.some(failure => failure.kind === 'unconfirmed')) reply(true, { kind: 'unconfirmed', scope });
  };
  const run = async () => {
    for (const [index, save] of saves.entries()) {
      if (state.disposed) return;
      const { scope, patch, baseline } = save;
      const dest = save.destination.key;
      const prior = history.unverified.get(dest) ?? new Map<string, UnverifiedWrite>();
      const first = save.pendingFrom ?? request;
      history.confirmed = history.confirmed.filter(edit => edit.generation === action.generation && edit.request >= first);
      const effects = history.confirmed.filter(edit => edit.destination === dest && edit.request < request).flatMap(edit => edit.changes);
      const confirmed: FieldChange[] = [];
      const adopted: FieldChange[] = [];
      const settled: Record<string, string | boolean> = {};
      let failure: Failure | undefined = save.rejected ? { kind: 'failed', scope, error: t('settings.invalid_value') } : undefined;
      if (Object.keys(patch).length > 0) {
        const result = await new Promise<SettingsSettlement>((resolve) => {
          commitSettings(state, { ...action, scope, patch, baseline: advanceBaseline(baseline, effects),
            batch: { preserveSession, destination: save.destination, confirmed, adopted,
              baselines: new Map([...save.baselines].map(([key, base]) => [key, advanceBaseline(base, effects)])), unverified: prior },
          }, token,
            result => result.pending ? markUnknown(scope) : resolve(result));
        });
        Object.assign(settled, settingsTargets(result.saved));
        if (result.unverified) unverified[scope] = settingsTargets(result.unverified);
        if (prior.size) history.unverified.set(dest, prior);
        else history.unverified.delete(dest);
        if (result.unconfirmed) failure = { kind: 'unconfirmed', scope, reason: result.error };
        else if (result.error !== undefined) failure = { kind: 'failed', scope, error: result.error };
      }
      if (save.preset && save.persistPreset && !timedOut) {
        const wait = setTimeout(() => markUnknown(scope), 5000);
        wait.unref();
        try {
          const before = advanceBaseline({ presetDefault: save.preset.base }, effects);
          const base = before.presetDefault;
          await save.persistPreset(save.preset.desired, { explicit: typeof base === 'string' ? base : null },
            () => !state.disposed, () => timedOut);
          confirmed.push({ key: 'presetDefault', before, after: { presetDefault: save.preset.desired } });
          settled.presetDefault = save.preset.desired;
        } catch (error) {
          failure = timedOut ? { kind: 'unconfirmed', scope } : { kind: 'failed', scope, error };
        } finally {
          clearTimeout(wait);
        }
      }
      if (Object.keys(settled).length > 0) {
        saved[scope] = settled;
        if (action.scope === 'settings' && deliveryAllowed(state, token)) state.settingsScope = scope;
      }
      if (confirmed.length) history.confirmed.push({ request, generation: action.generation, destination: dest, changes: confirmed });
      if (adopted.length) history.confirmed.push({ request, generation: action.generation, destination: store, changes: adopted });
      if (failure !== undefined) failures.push(failure);
      if (timedOut) {
        failures.push(...saves.slice(index + 1).map<Failure>(({ scope }) => ({ kind: 'unconfirmed', scope })));
        break;
      }
    }
    reply(false);
  };
  lane.tail = lane.tail.then(run)
    .catch(error => reply(false, { kind: 'failed', scope: state.settingsScope, error }));
}
