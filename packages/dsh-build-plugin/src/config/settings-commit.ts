import { t } from '../i18n.js';
import { diagnosticText } from '../runtime/model-diagnostics.js';
import { isDeepStrictEqual } from 'node:util';
import { deliveryAllowed, deliveryToken } from '../runtime/session-transition.js';
import { currentLiveEntryOf, liveTableOf, type RuntimeState } from '../runtime/state.js';
import type { ConfigStore, DisplayLayer, ScalarSettingsPatch, ScopeId, StatusLayer } from './scopes.js';
import { readWorkspaceSection, updateWorkspaceSection } from './workspace.js';

export type SettingsPatch = ScalarSettingsPatch & { display?: DisplayLayer; status?: StatusLayer };

export type SettingsIntent = {
  sessionId: string;
  generation: number;
  requestId: string;
  scope: ScopeId;
  patch: SettingsPatch;
  baseline?: Record<string, unknown>;
  batch?: {
    destination?: SettingsDestination;
    confirmed?: FieldChange[];
    adopted?: FieldChange[];
    preserveSession: ReadonlySet<string>;
    baselines?: ReadonlyMap<string, Record<string, unknown>>;
    unverified?: Map<string, UnverifiedWrite>;
  };
};

export type SettingsSettlement = {
  saved: SettingsPatch;
  unconfirmed: boolean;
  unverified?: SettingsPatch;
  pending?: true;
  error?: unknown;
};

export type UnverifiedWrite = {
  target: boolean | string;
  baseline: Record<string, unknown>;
};

type SurfaceToken = ReturnType<typeof deliveryToken>;
type Report = (result: SettingsSettlement, token: SurfaceToken) => void;

const writes = new Map<string | object, Promise<void>>();
const unknownWrites = new Set<string | object>();
const pendingByStore = new WeakMap<ConfigStore, number>();

export function settingsWritePending(store: ConfigStore): boolean {
  return pendingByStore.has(store);
}
type AppearanceView = 'display' | 'status';

const views = new WeakMap<ConfigStore, Partial<Record<AppearanceView, number>>>();

export function settingsViewRevision(store: ConfigStore, view: AppearanceView, refresh = false): number | undefined {
  let versions = views.get(store);
  if (refresh) return versions?.[view];
  if (!versions) {
    versions = {};
    views.set(store, versions);
  }
  const revision = (versions[view] ?? 0) + 1;
  versions[view] = revision;
  return revision;
}

const latest = new WeakMap<object, Map<string, string>>();
const lastRequest = new WeakMap<object, { generation: number; id: number }>();

const DISPLAY_PRESET = 'display.preset';
const displayKey = (id: string) => `display.overrides.${id}`;
const statusKey = (id: string) => `status.items.${id}`;
const legacyDisplayKeys: Readonly<Record<string, string>> = {
  tools: 'showTool', thinking: 'showThinking', turnBoundary: 'showTurn', stepBoundary: 'showStep',
};

function selectFields(
  patch: SettingsPatch,
  keep: (key: string, value: boolean | string) => boolean,
): SettingsPatch {
  const { display, status, ...scalar } = patch;
  const selected: SettingsPatch = Object.fromEntries(Object.entries(scalar).filter(([key, value]) => keep(key, value)));
  if (display?.preset !== undefined && keep(DISPLAY_PRESET, display.preset)) {
    selected.display = { preset: display.preset };
  }
  const overrides = Object.fromEntries(Object.entries(display?.overrides ?? {}).filter(([id, value]) => keep(displayKey(id), value)));
  if (Object.keys(overrides).length > 0) selected.display = { overrides };
  const items = Object.fromEntries(Object.entries(status?.items ?? {}).filter(([id, value]) => keep(statusKey(id), value)));
  if (Object.keys(items).length > 0) selected.status = { items };
  return selected;
}

function objectOf(value: unknown): Record<string, unknown> {
  if (value !== null && typeof value === 'object' && !Array.isArray(value)) return value as Record<string, unknown>;
  return {};
}

function atPath(section: Record<string, unknown>, key: string): unknown {
  return key.split('.').reduce<unknown>((parent, part) => objectOf(parent)[part], section);
}

function displayForComparison(display: unknown): unknown {
  const section = objectOf(display);
  if (!isDeepStrictEqual(section.overrides, {})) return display;
  const { overrides: _, ...rest } = section;
  return rest;
}

function targetUnchanged(before: Record<string, unknown>, after: Record<string, unknown>, key: string): boolean {
  if (key === DISPLAY_PRESET) return isDeepStrictEqual(displayForComparison(before.display), displayForComparison(after.display));
  if (key.startsWith('display.overrides.')) {
    const id = key.slice('display.overrides.'.length);
    const legacy = legacyDisplayKeys[id];
    const paths = [key, DISPLAY_PRESET, `display.items.${id}`];
    if (legacy) paths.push(legacy);
    return paths.every((path) => isDeepStrictEqual(atPath(before, path), atPath(after, path)));
  }
  return isDeepStrictEqual(atPath(before, key), atPath(after, key));
}

function targetReached(section: Record<string, unknown>, key: string, target: string | boolean): boolean {
  if (atPath(section, key) !== target) return false;
  if (key !== DISPLAY_PRESET) return true;
  const overrides = atPath(section, 'display.overrides');
  return overrides === undefined || isDeepStrictEqual(overrides, {});
}

function mergeSettingsPatch(section: Record<string, unknown>, patch: SettingsPatch): Record<string, unknown> {
  const { display, status, ...changes } = patch;
  const merged: Record<string, unknown> = changes;
  if (display !== undefined) {
    const current = objectOf(section.display);
    merged.display = display.preset === undefined
      ? { ...current, overrides: { ...objectOf(current.overrides), ...display.overrides } }
      : { ...current, preset: display.preset, overrides: {} };
  }
  if (status !== undefined) {
    const current = objectOf(section.status);
    merged.status = { ...current, items: { ...objectOf(current.items), ...status.items } };
  }
  return merged;
}

function settingsConflict(): Error {
  return Object.assign(new Error('The saved setting has changed'), { code: 'SETTINGS_CONFLICT' });
}

function requireUnchanged(patch: SettingsPatch, before: Record<string, unknown> | undefined, after: Record<string, unknown>): void {
  if (before === undefined) return;
  selectFields(patch, (key) => {
    if (!targetUnchanged(before, after, key)) throw settingsConflict();
    return true;
  });
}

export function isSettingsConflict(error: unknown): boolean {
  return typeof error === 'object' && error !== null
    && (('code' in error && error.code === 'SETTINGS_CONFLICT')
      || ('name' in error && error.name === 'SettingsConflictError'));
}

export function settingsSurfaceToken(
  state: RuntimeState,
  address: Pick<SettingsIntent, 'sessionId' | 'generation' | 'requestId'>,
): SurfaceToken | null {
  const token = deliveryToken(state);
  if (token.entry === null || !deliveryAllowed(state, token)
      || token.identity.sessionId !== address.sessionId || token.generation !== address.generation
      || typeof address.requestId !== 'string' || !/^[1-9][0-9]*$/.test(address.requestId)) return null;
  const id = Number(address.requestId);
  const previous = lastRequest.get(state);
  if (!Number.isSafeInteger(id) || (previous?.generation === token.generation && id <= previous.id)) return null;
  lastRequest.set(state, { generation: token.generation, id });
  return token;
}

type Section = Record<string, unknown>;
export type FieldChange = { key: string; before: Section; after: Section };
function fieldChange(key: string, before: Section, after: Section): FieldChange {
  // A profile section also contains unrelated session metadata. Keep just the
  // scalar or appearance group needed for this field comparison.
  const root = key.split('.')[0]!;
  const pick = (section: Section) => root === 'display'
    ? { display: section.display, ...Object.fromEntries(Object.values(legacyDisplayKeys).map(id => [id, section[id]])) }
    : { [root]: section[root] };
  return structuredClone({ key, before: pick(before), after: pick(after) });
}
type SettingsDestination = ReturnType<typeof bindSettingsDestination>;

export function bindSettingsDestination(store: ConfigStore, scope: ScopeId) {
  if (scope === 'session') return { store, key: store, path: '', user: null };
  if (scope === 'project') {
    const path = store.projectSettingsPath();
    return { store, key: path, path, user: null };
  }
  const layer = store.userSettings;
  const user = layer?.bindForWrite?.() ?? layer;
  // Cordis may provide a fresh proxy for the same settings service on each
  // lookup. The document and namespace identify the stored field across edits.
  const path = layer?.documentPath ?? '';
  return { store, key: path ? 'dsh-build:' + path : layer ?? store, path, user };
}

// Replay only the paths changed by our acknowledged edit. Other items and legacy
// aliases still participate in targetUnchanged when we compare to live storage.
export function advanceBaseline(section: Section, changes: readonly FieldChange[]): Section {
  if (!changes.length) return section;
  const next = structuredClone(section);
  for (const { key, before, after } of changes) {
    if (!targetUnchanged(before, next, key)) continue;
    const paths = key === DISPLAY_PRESET ? [key, 'display.overrides'] : [key];
    for (const path of paths) {
      const parts = path.split('.');
      const leaf = parts.pop()!;
      let parent = next;
      for (const part of parts) {
        parent[part] = objectOf(parent[part]);
        parent = objectOf(parent[part]);
      }
      const value = atPath(after, path);
      if (value === undefined) delete parent[leaf];
      else parent[leaf] = structuredClone(value);
    }
  }
  return next;
}

export function commitSettings(
  state: RuntimeState,
  intent: SettingsIntent,
  token: SurfaceToken,
  report: Report,
  waitMs = 5000,
): void {
  const entry = token.entry;
  const bound = intent.batch?.destination;
  const store = bound?.store ?? entry?.configStore;
  if (!entry || (!bound && !deliveryAllowed(state, token))) return;
  if (!store) {
    report({ saved: {}, unconfirmed: false, error: new Error('Settings are unavailable') }, token);
    return;
  }
  const { scope, patch } = intent;
  let destination: SettingsDestination;
  try {
    destination = bound ?? bindSettingsDestination(store, scope);
  } catch (error) {
    report({ saved: {}, unconfirmed: false, error }, token);
    return;
  }
  const { user, path } = destination;
  const writeKey = path || destination.key;
  if (scope !== 'session' && intent.batch !== undefined && unknownWrites.has(writeKey)) {
    report({ saved: {}, unconfirmed: true }, token);
    return;
  }
  let fields = latest.get(store);
  if (fields === undefined) {
    fields = new Map();
    latest.set(store, fields);
  }
  const owner = fields;
  const request = `${intent.generation}:${intent.requestId}`;
  const keys: string[] = [];
  selectFields(patch, (key) => { keys.push(key); return true; });
  // The timeline shortcut keeps its existing latest-request semantics.
  // Panel requests are already serialized in the window's edit lane.
  if (!intent.batch) {
    if (patch.display?.preset !== undefined) {
      for (const key of owner.keys()) {
        if (key.startsWith('display.overrides.')) owner.set(key, request);
      }
    }
    for (const key of keys) owner.set(key, request);
  }
  const isLatest = (key: string) => intent.batch !== undefined || owner.get(key) === request;
  const sourceLive = () => !state.disposed && liveTableOf(state).get(entry.sessionId) === entry && entry.configStore === store;
  const isLive = () => !state.disposed && (scope !== 'session' || sourceLive());
  const sessionSection = () => ({ ...store.explicitSessionScalars(), ...store.explicitSessionAppearance() });
  const current = () => selectFields(patch, isLatest);
  const apply = (confirmed: SettingsPatch, appliedScope: ScopeId) => {
    const { display, status, ...scalar } = appliedScope === 'session' || intent.batch === undefined
      ? confirmed
      : selectFields(confirmed, key => !intent.batch?.preserveSession.has(key)
        && !(key.startsWith('display.') && intent.batch?.preserveSession.has(DISPLAY_PRESET)));
    const before = intent.batch?.adopted && sessionSection();
    if (Object.keys(scalar).length > 0) store.applyScalarSettings(scalar, appliedScope);
    if (display !== undefined) {
      store.applyDisplaySettings(display, appliedScope, (id) => {
        const itemRequest = owner.get(displayKey(id));
        return (intent.batch === undefined && itemRequest !== undefined && itemRequest !== request)
          || Boolean(intent.batch?.preserveSession.has(displayKey(id)));
      });
    }
    if (status !== undefined) store.applyStatusSettings(status, appliedScope);
    if (before) {
      const after = sessionSection();
      selectFields({ ...scalar, display, status }, key => {
        intent.batch?.adopted?.push(fieldChange(key, before, after));
        return true;
      });
    }
  };
  const unverified = intent.batch?.unverified;
  let reconciled: Map<string, UnverifiedWrite> | undefined;
  let observedChanges: FieldChange[] = [];
  const observePriorWrites = (section: Record<string, unknown>) => {
    if (!unverified?.size) return;
    reconciled = new Map([...unverified].filter(([key, write]) => targetReached(section, key, write.target)));
    observedChanges = [...reconciled].map(([key, write]) => fieldChange(key, write.baseline, section));
    intent.batch?.confirmed?.push(...observedChanges);
  };
  const notify = (result: SettingsSettlement) => {
    if (intent.batch === undefined && (!deliveryAllowed(state, token) || !keys.every(isLatest))) return;
    if (!result.pending && unverified) {
      if (reconciled) {
        for (const key of unverified.keys()) {
          if (!reconciled.has(key) || keys.includes(key)) unverified.delete(key);
        }
      }
      if (result.unverified) {
        const uncertain = result.unverified;
        selectFields(uncertain, (key, target) => {
          const baseline = intent.batch?.baselines?.get(key) ?? intent.baseline ?? {};
          unverified.set(key, { target, baseline: advanceBaseline(baseline, observedChanges) });
          return true;
        });
      }
    }
    report(result, token);
  };

  let failure: unknown;
  const acceptedAt = (changes: SettingsPatch, before: Record<string, unknown> | undefined,
    after: Record<string, unknown>, initial = true): SettingsPatch => {
    if (intent.batch === undefined || before === undefined) {
      requireUnchanged(changes, before, after);
      return changes;
    }
    return selectFields(changes, key => {
      const baseline = (initial ? intent.batch?.baselines?.get(key) : undefined) ?? before;
      const keep = targetUnchanged(baseline, after, key)
        || (initial && targetUnchanged(advanceBaseline(baseline, observedChanges), after, key));
      if (!keep) failure = settingsConflict();
      return keep;
    });
  };
  const verifiedTarget = (section: Record<string, unknown>, key: string, target: string | boolean) =>
    reconciled?.has(key) === true && targetReached(section, key, target);
  const writesAt = (changes: SettingsPatch, section: Record<string, unknown>) =>
    selectFields(changes, (key, target) => !verifiedTarget(section, key, target));

  if (scope === 'session') {
    if (!sourceLive()) {
      notify({ saved: {}, unconfirmed: false, error: new Error(t('settings.source_closed')) });
      return;
    }
    let accepted = patch;
    try {
      if (intent.batch !== undefined) {
        accepted = acceptedAt(patch, intent.baseline, {
          ...store.explicitSessionScalars(),
          ...store.explicitSessionAppearance(),
        });
      }
    } catch (error) {
      notify({ saved: {}, unconfirmed: false, error });
      return;
    }
    apply(accepted, scope);
    if (currentLiveEntryOf(state) === entry) {
      try { entry.recomputeConfigs?.(); }
      catch (error) { failure = new Error(t('settings.apply_failed', { reason: diagnosticText(String(error)) })); }
    }
    notify({ saved: accepted, unconfirmed: false, ...(failure !== undefined && { error: failure }) });
    return;
  }

  let started = false;
  let expiredInQueue = false;
  const timeout = () => {
    if (!started) {
      expiredInQueue = true;
      notify({ saved: {}, unconfirmed: true });
    } else {
      unknownWrites.add(writeKey);
      notify({ saved: {}, unconfirmed: true, pending: true });
    }
  };
  const queuedTimer = intent.batch === undefined ? undefined : setTimeout(timeout, waitMs);
  queuedTimer?.unref();
  const run = async () => {
    if (expiredInQueue || !isLive() || !keys.some(isLatest)) {
      clearTimeout(queuedTimer);
      if (intent.batch && !expiredInQueue) notify({ saved: {}, unconfirmed: false, error: new Error('Settings closed') });
      return;
    }
    started = true;
    const timer = queuedTimer ?? setTimeout(timeout, waitMs);
    timer.unref();
    let intended = current();
    let attempted: SettingsPatch = {};
    let readbackStarted = false;
    let result: SettingsSettlement;
    try {
      let read: () => Record<string, unknown>;
      let readAfterError: { section: Record<string, unknown>; before: Record<string, unknown>; error: unknown } | undefined;
      if (scope === 'project') {
        let verifiedSection: Record<string, unknown> | undefined;
        await updateWorkspaceSection(path, (section) => {
          intended = isLive() ? current() : {};
          observePriorWrites(section);
          intended = acceptedAt(intended, intent.baseline, section);
          attempted = writesAt(intended, section);
          if (Object.keys(attempted).length > 0) return mergeSettingsPatch(section, attempted);
          verifiedSection = section;
          return undefined;
        });
        if (Object.keys(intended).length === 0) {
          notify({ saved: {}, unconfirmed: false, error: failure });
          return;
        }
        read = () => verifiedSection ?? readWorkspaceSection(path);
      } else {
        if (user === null) throw new Error('User settings are unavailable');
        const snapshot = () => user.commitSnapshot?.()
          ?? { revision: undefined, section: user.readUserSection?.() ?? {} };
        let before = snapshot();
        observePriorWrites(before.section ?? {});
        intended = acceptedAt(intended, intent.baseline, before.section ?? {});
        for (let attempt = 0; ; attempt += 1) {
          if (Object.keys(intended).length === 0) {
            notify({ saved: {}, unconfirmed: false, error: failure });
            return;
          }
          attempted = writesAt(intended, before.section ?? {});
          if (Object.keys(attempted).length === 0) break;
          try {
            const preset = attempted.display?.preset;
            if (preset === undefined) {
              await user.update(attempted, before.revision);
            } else {
              if (user.replaceDisplayPreset === undefined) throw new Error('Display settings are unavailable');
              await user.replaceDisplayPreset(preset, before.revision);
            }
            break;
          } catch (error) {
            if (!isSettingsConflict(error)) {
              if (intent.batch === undefined) throw error;
              // DSH SettingsForms.write calls describe() after configEditor.edit has finished.
              readbackStarted = true;
              const section = snapshot().section ?? {};
              readAfterError = { section, before: before.section ?? {}, error };
              break;
            }
            if (attempt > 0 || !isLive()) throw error;
            const after = snapshot();
            intended = acceptedAt(intent.batch === undefined ? current() : intended,
              before.section ?? {}, after.section ?? {}, false);
            before = after;
          }
        }
        read = () => (Object.keys(attempted).length === 0 ? before.section : snapshot().section) ?? {};
      }
      readbackStarted = true;
      const saved = readAfterError?.section ?? read();
      attempted = {};
      let unconfirmed = false;
      const confirmed = selectFields(intended, (key, value) => {
        const matches = targetReached(saved, key, value) && (readAfterError === undefined
          || !targetReached(readAfterError.before, key, value) || verifiedTarget(readAfterError.before, key, value));
        if (!matches && readAfterError === undefined) {
          unconfirmed = true;
        } else if (!matches && readAfterError !== undefined) {
          failure ??= targetUnchanged(readAfterError.before, saved, key)
            ? readAfterError.error
            : settingsConflict();
        }
        return matches;
      });
      selectFields(confirmed, key => {
        const before = intent.batch?.baselines?.get(key) ?? intent.baseline;
        if (before) intent.batch?.confirmed?.push(fieldChange(key, advanceBaseline(before, observedChanges), saved));
        return true;
      });
      result = { saved: confirmed, unconfirmed, ...(failure !== undefined && { error: failure }) };
    } catch (error) {
      result = { saved: {}, unconfirmed: readbackStarted, error,
        ...(readbackStarted && intent.batch !== undefined && Object.keys(attempted).length > 0 && { unverified: attempted }),
      };
    } finally {
      clearTimeout(timer);
      unknownWrites.delete(writeKey);
    }

    if (Object.keys(result.saved).length > 0 && sourceLive()) {
      try {
        apply(selectFields(result.saved, isLatest), scope);
        if (currentLiveEntryOf(state) === entry) {
          entry.recomputeConfigs?.();
          (state.sideParent ?? state).sideChats?.refreshSharedSettings(state);
        }
      } catch (error) {
        result.error = new Error(t('settings.apply_failed', { reason: diagnosticText(String(error)) }));
      }
    }
    notify(result);
  };
  pendingByStore.set(store, (pendingByStore.get(store) ?? 0) + 1);
  const pending = (writes.get(writeKey) ?? Promise.resolve()).then(run);
  const tail = pending.catch((error: unknown) => notify({ saved: {}, unconfirmed: true, error }));
  writes.set(writeKey, tail);
  void tail.then(() => {
    if (writes.get(writeKey) === tail) writes.delete(writeKey);
    const remaining = (pendingByStore.get(store) ?? 1) - 1;
    if (remaining === 0) pendingByStore.delete(store);
    else pendingByStore.set(store, remaining);
  });
}
