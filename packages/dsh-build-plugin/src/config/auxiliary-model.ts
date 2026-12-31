import { isDeepStrictEqual } from 'node:util';
import type { Context } from '@deepseek-ai/cordis';
import type {} from '@deepseek-ai/dsh-auxiliary-model';
import type { AuxiliarySlotDescriptor, AuxiliaryTaskPreference } from '@deepseek-ai/dsh-auxiliary-model/types';
import { describeProfile, profileOps, type ProfileEntry, type ProfileForm } from './profile-settings.js';
import { activeModelSelectionOf, currentLiveEntryOf, type RuntimeState } from '../runtime/state.js';
import type { ModelCatalog, ModelIssue } from '../runtime/model-catalog.js';
import { t } from '../i18n.js';

type Route = { provider: string; model: string };
type Source = NonNullable<AuxiliaryTaskPreference['model']> | 'automatic';
export type Preference = { model?: Source; reasoningEffort?: string };
export type AuxiliaryDraft = { model: Source | null; reasoningEffort: string | null };
type Groups = Awaited<ReturnType<ModelCatalog['read']>>;
type Policy = Pick<AuxiliarySlotDescriptor, 'defaultModel' | 'defaultEffort'>;

// RC.2 leaves the preference rows mounted when the declaring plugins are off.
const builtins = {
  'session-title': { defaultModel: 'auxiliary', defaultEffort: 'lowest' },
  translation: { defaultModel: 'auxiliary', defaultEffort: 'lowest' },
  'timeline-report': { defaultModel: 'auxiliary', defaultEffort: 'inherit' },
  'auto-review': { defaultModel: 'primary', defaultEffort: 'inherit' },
} as const satisfies Record<string, Policy>;
type TaskId = keyof typeof builtins;
export type AuxiliaryId = 'shared' | TaskId;
const ids: AuxiliaryId[] = ['shared', ...Object.keys(builtins) as TaskId[]];

function identifier(value: unknown): value is string {
  return typeof value === 'string' && !!value.trim() && !/[\p{Cc}\p{Cf}\p{Bidi_Control}\u2028\u2029]/u.test(value);
}

function fixed(value: unknown): value is Route {
  return !!value && typeof value === 'object' && Object.keys(value).length === 2
    && 'provider' in value && identifier(value.provider) && 'model' in value && identifier(value.model);
}

export function auxiliaryForm(id: AuxiliaryId): ProfileForm<Preference> {
  if (!ids.includes(id)) throw new Error(t('profile.invalid'));
  return {
    ns: id === 'shared' ? 'auxiliary-model' : 'auxiliary-model-' + id,
    fields: {
      model: value => fixed(value) || (id === 'shared' ? value === 'automatic' : value === 'primary' || value === 'auxiliary'),
      reasoningEffort: identifier,
    },
  };
}

interface Model extends Route {
  efforts: string[];
  defaultEffort?: string;
  issue?: ModelIssue;
}

interface Directory {
  primary?: Route;
  automatic: Route | 'primary' | null;
  models: Model[];
  failures: { provider: string; issue: ModelIssue }[];
  unavailable: boolean;
}

interface Resolution {
  source: Source;
  route?: Route;
  policy: 'lowest' | 'inherit' | 'default' | 'explicit';
  effort?: string;
  ignoredEffort?: string;
  issue?: ModelIssue;
}

interface Task {
  id: AuxiliaryId;
  entry: ProfileEntry<Preference>;
  registered?: boolean;
  enabled?: boolean;
  mode?: string;
  defaultModel: 'primary' | 'auxiliary' | 'automatic';
  defaultEffort: 'lowest' | 'inherit';
}

function routeInfo(directory: Directory, source: Source, shared?: Resolution) {
  const target = source === 'auxiliary' ? shared?.route : source === 'automatic' ? directory.automatic : source;
  const route = target === 'primary' ? directory.primary : target ?? undefined;
  const model = route && directory.models.find(item => item.provider === route.provider && item.model === route.model);
  const issue = model ? model.issue : !route || directory.unavailable ? 'unavailable' as const
    : directory.failures.find(item => item.provider === route.provider)?.issue ?? 'removed' as const;
  return { route, model, issue };
}

function resolve(task: Task, directory: Directory, value: Preference, shared?: Resolution): Resolution {
  const source = value.model ?? task.defaultModel;
  const { route, model, issue } = routeInfo(directory, source, shared);
  const policy = value.reasoningEffort !== undefined ? 'explicit' : task.defaultEffort === 'lowest' ? 'lowest'
    : source === 'auxiliary' ? 'inherit' : 'default';
  if (task.id === 'shared' && task.entry.revision === undefined) {
    return { source, policy, issue: 'unavailable' };
  }
  if (issue || !model) return { source, policy, route, issue };
  const effort = value.reasoningEffort ?? (policy === 'inherit' ? shared?.effort : policy === 'lowest' ? model.efforts[0] : undefined);
  if (effort !== undefined && !model.efforts.includes(effort)) {
    if (policy === 'explicit' && task.id !== 'shared') return { source, policy, route, effort, issue: 'effort' };
    return { source, policy, route, effort: model.defaultEffort, ignoredEffort: effort };
  }
  return { source, policy, route, effort: effort ?? model.defaultEffort, ignoredEffort: policy === 'inherit' ? shared?.ignoredEffort : undefined };
}

function readTasks(ctx: Context, state: RuntimeState) {
  const profile = describeProfile(ctx);
  const service = ctx.get('auxiliaryModel');
  let slots: AuxiliarySlotDescriptor[] | undefined;
  try { slots = service?.list(); } catch { /* Registration stays unknown. */ }
  const tasks: Task[] = ids.map(id => {
    const entry = profile.entry(auxiliaryForm(id));
    const slot = slots?.find(item => item.id === id && item.settingsNs === entry.ns);
    if (!service) {
      entry.access = 'missing';
      entry.reason = t('aux.unavailable');
    } else if (!slots && entry.access === 'available') {
      entry.access = 'unknown';
      entry.reason = t('aux.tasks_unknown');
    }
    if (id === 'shared') return { id, entry, defaultModel: 'automatic', defaultEffort: 'inherit' };
    const { defaultModel, defaultEffort } = slot ?? builtins[id];
    const task: Task = { id, entry, defaultModel, defaultEffort, registered: slots && !!slot };
    if (!slot) return task;
    if (id === 'translation') {
      const { provider } = profile.entry<{ provider: string }>({ ns: 'cot-translation', fields: {
        provider: value => value === 'llm' || value === 'bing' || value === 'google',
      } }).value;
      task.mode = provider;
      task.enabled = provider === undefined ? undefined : provider === 'llm';
    } else if (id === 'timeline-report') {
      task.enabled = profile.entry<{ reportsEnabled: boolean }>({ ns: slot.rowId ?? 'timeline-experimental',
        fields: { reportsEnabled: value => typeof value === 'boolean' } }).value.reportsEnabled;
    } else if (id === 'auto-review') {
      const session = currentLiveEntryOf(state)?.session;
      const presets = ctx.get('permissionPresets') as { current(session: object): string } | undefined;
      try {
        if (session && presets) task.enabled = presets.current(session) === 'auto';
      } catch { /* No evidence for the active preset. */ }
    } else {
      task.enabled = true;
    }
    return task;
  });
  return { profile: profile.profile, service, tasks };
}

export function readAuxiliary(ctx: Context, state: RuntimeState, groups: Groups | undefined) {
  const { profile, service, tasks } = readTasks(ctx, state);
  let primary: Route | undefined;
  try { primary = activeModelSelectionOf(state); } catch { /* No confirmed primary route. */ }
  const directory: Directory = {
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
    } catch { /* Blocked discovery must not become a primary-model fallback. */ }
  }
  const sharedTask = tasks[0]!;
  const shared = resolve(sharedTask, directory, sharedTask.entry.value);
  const rows = tasks.map(task => {
    const actual = resolve(task, directory, task.entry.value, shared);
    const modes: (Source | null)[] = task.id === 'shared' ? [null, 'automatic'] : [null, 'primary', 'auxiliary'];
    const sources = modes.map(model => {
      const source = model ?? task.entry.base.model ?? task.defaultModel;
      const info = routeInfo(directory, source, shared);
      return { model, source, route: info.route, issue: info.issue };
    });
    return { ...task, actual, sources };
  });
  return { profile, ...directory, rows };
}

export type AuxiliaryView = ReturnType<typeof readAuxiliary>;

export function previewAuxiliary(view: AuxiliaryView, id: string, draft: AuxiliaryDraft) {
  const row = view.rows.find(item => item.id === id);
  if (!row || !draft || typeof draft !== 'object' || !Object.hasOwn(draft, 'model')
      || !Object.hasOwn(draft, 'reasoningEffort') || Object.keys(draft).length !== 2) throw new Error(t('profile.invalid'));
  const { entry } = row;
  if (entry.access !== 'available') throw new Error(entry.reason ?? t('profile.no_field', { field: entry.ns }));
  const ops = profileOps(auxiliaryForm(row.id), entry, draft);
  if (!ops.length) throw new Error(t('profile.unchanged'));
  const value: Preference = {
    model: draft.model ?? entry.base.model,
    reasoningEffort: draft.reasoningEffort ?? entry.base.reasoningEffort,
  };
  const next = resolve(row, view, value, view.rows[0]!.actual);
  if (next.issue || (draft.reasoningEffort !== null && next.ignoredEffort)) {
    throw new Error(next.issue === 'effort' || next.ignoredEffort ? t('aux.effort_invalid')
      : next.issue === 'removed' ? t('aux.removed') : next.issue === 'unauthorized' ? t('model.unauthorized') : t('aux.unknown_route'));
  }
  const affected = view.rows.flatMap(task => {
    if (task.id === 'shared') return [];
    if (id !== 'shared' && task.id !== id) return [];
    if (id === 'shared' && task.actual.source !== 'auxiliary') return [];
    if (id === 'shared' && isDeepStrictEqual(row.actual.source, next.source) && task.actual.policy !== 'inherit') return [];
    const after = id === 'shared' ? resolve(task, view, task.entry.value, next) : next;
    if (after.issue === 'effort') {
      throw new Error(task.id + ' · ' + after.effort + ' · ' + t('aux.effort_invalid'));
    }
    return [{ id: task.id, registered: task.registered, enabled: task.enabled, before: task.actual, after }];
  });
  const crosses = (before: Resolution, after: Resolution) =>
    before.route?.provider !== after.route?.provider || view.primary?.provider !== after.route?.provider;
  return { id: row.id, draft, next, affected, crossProvider: crosses(row.actual, next)
    || affected.some(task => crosses(task.before, task.after)) };
}
