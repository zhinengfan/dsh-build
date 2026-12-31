import { isDeepStrictEqual } from 'node:util';
import type { Context } from '@deepseek-ai/cordis';
import type { SettingsDescriptor, SettingsPathOp } from '@deepseek-ai/dsh-settings';
import z from '@deepseek-ai/schemastery';
import { t } from '../i18n.js';
import { diagnosticLimit, diagnosticText, sensitiveDiagnostic } from '../runtime/model-diagnostics.js';

/** The caller supplies a fixed namespace and its public, top-level fields. Never accept a form from the UI. */
export interface ProfileForm<T extends object> {
  ns: string;
  fields: { [K in keyof T]-?: (value: unknown) => boolean };
}

export interface ProfileEntry<T extends object> {
  profile: string;
  ns: string;
  revision?: number;
  access: 'available' | 'missing' | 'denied' | 'unknown';
  reason?: string;
  user: Partial<T>;
  base: Partial<T>;
  value: Partial<T>;
}

/** Missing key = leave alone. Null = restore inheritance with a path unset. */
export type ProfileEdit<T extends object> = { [K in keyof T]?: T[K] | null };

export interface ProfileResult<T extends object> {
  status: 'missing' | 'denied' | 'conflict' | 'unknown' | 'saved';
  current: ProfileEntry<T>;
  fields: string[];
  /** Machine-readable host rejection, independent of the localized detail. */
  code?: string;
  reason?: string;
  saved: boolean;
  effective: boolean;
}

export function settingsFailure(error: unknown) {
  const facts = error && typeof error === 'object' ? error as { code?: unknown; message?: unknown } : {};
  const code = typeof facts.code === 'string' && facts.code.length <= 64 && /^[A-Z_0-9]{1,64}$/.test(facts.code)
    && !sensitiveDiagnostic(facts.code) ? facts.code : '';
  const message = typeof facts.message === 'string' ? facts.message : typeof error === 'string' ? error : '';
  const withinLimit = message.length <= diagnosticLimit;
  const denied = /^(EACCES|EPERM|EROFS|(?:SETTINGS_)?(?:READ_?ONLY|WRITE_DENIED|ACCESS_DENIED|FORBIDDEN))$/.test(code)
    || withinLimit && /\bread[- ]only\b|\bpermission denied\b|\bwrite (?:denied|forbidden)\b|^Config field .* is not volatile$|^Configuration for .* is overridden by a home patch or command-line overlay$/i.test(message);
  const missing = withinLimit && /^No configurable plugin entry |^Plugin entry .* (?:has no volatile fields|is no longer configurable)$|^Configuration (?:entry is no longer available|plugin is no longer active)$/.test(message);
  // Do not display stack traces, document excerpts or unbounded error objects.
  const cleaned = diagnosticText(message);
  const detail = cleaned === t('model.diagnostic_hidden') || !/[\r\n]/.test(message)
    ? cleaned.slice(0, 200) : diagnosticText(message.split(/[\r\n]/, 1)[0] ?? '').slice(0, 200);
  return {
    code,
    access: denied ? 'denied' as const : missing ? 'missing' as const : 'unknown' as const,
    reason: [code, detail].filter(Boolean).join(' ') || t('profile.unknown'),
  };
}

// The redaction sidecar only describes the current value. An unset branch of
// a union can still contain a secret that a future whole-field edit would touch.
function containsSecret(field: z): boolean {
  return field.meta.role === 'secret' || Object.values(field.dict ?? {}).some(containsSecret)
    || !!field.inner && containsSecret(field.inner) || !!field.list?.some(containsSecret);
}

function readLayer<T extends object>(form: ProfileForm<T>, layer: unknown): Partial<T> {
  if (layer === undefined) return {};
  if (!layer || typeof layer !== 'object' || Array.isArray(layer)) throw new Error(t('profile.invalid'));
  const result: Partial<T> = {};
  for (const key of Object.keys(form.fields) as (keyof T & string)[]) {
    if (!Object.hasOwn(layer, key)) continue;
    const value: unknown = Reflect.get(layer, key);
    if (value === undefined) continue;
    if (!form.fields[key](value)) throw new Error(t('profile.invalid', { field: key }));
    result[key] = structuredClone(value) as T[typeof key];
  }
  return result;
}

/** Take one redacted reading for related forms. Only the allowlisted fields leave this closure. */
export function describeProfile(ctx: Context) {
  let profile = t('profile.active');
  let rows: SettingsDescriptor[] = [];
  let denied = false;
  let canMutate = false;
  let failure: ReturnType<typeof settingsFailure> | undefined;
  try {
    const active: { name?: string } | undefined = ctx.get('profileContext');
    if (active?.name) profile = active.name;
    const settings = ctx.get('settings');
    if (settings?.describe) {
      rows = settings.describe({ redactSecrets: true });
      canMutate = typeof settings.mutate === 'function';
      denied = settings.writable === false;
    }
  } catch (error) {
    failure = settingsFailure(error);
  }
  return {
    profile,
    entry<T extends object>(form: ProfileForm<T>): ProfileEntry<T> {
      const empty: ProfileEntry<T> = { profile, ns: form.ns, access: 'missing', base: {}, user: {}, value: {} };
      if (failure) return { ...empty, ...failure };
      if (!Array.isArray(rows)) return empty;
      const matches = rows.filter(row => row?.ns === form.ns);
      const view = matches[0];
      if (matches.length !== 1 || !view || !Number.isSafeInteger(view.revision) || view.revision < 0) return empty;
      try {
        const schema = new z(view.schema as z);
        for (const key of Object.keys(form.fields)) {
          if (schema.meta.role === 'secret' || !schema.dict || !Object.hasOwn(schema.dict, key) || containsSecret(schema.dict[key]!)
              || view.secrets?.some(secret => !secret.path.length || secret.path[0] === key)) {
            return { ...empty, reason: t('profile.no_field', { field: key }) };
          }
        }
        return {
          profile, ns: form.ns, revision: view.revision,
          access: denied ? 'denied' : canMutate ? 'available' : 'missing',
          ...(denied && { reason: t('profile.read_only') }),
          user: readLayer(form, view.user), base: readLayer(form, view.base), value: readLayer(form, view.value),
        };
      } catch (error) {
        return { ...empty, ...settingsFailure(error) };
      }
    },
  };
}

export function profileOps<T extends object>(form: ProfileForm<T>, entry: ProfileEntry<T>, changes: ProfileEdit<T>): SettingsPathOp[] {
  const ops: SettingsPathOp[] = [];
  for (const key of Object.keys(changes)) {
    if (!Object.hasOwn(form.fields, key)) throw new Error(t('profile.no_field', { field: key }));
  }
  for (const key of Object.keys(form.fields) as (keyof T & string)[]) {
    if (!Object.hasOwn(changes, key)) continue;
    const value = changes[key];
    if (value !== null && !form.fields[key](value)) {
      throw new Error(t('profile.no_field', { field: key }));
    }
    if (value === null) {
      if (Object.hasOwn(entry.user, key)) ops.push({ op: 'unset', path: [key] });
    } else if (!isDeepStrictEqual(entry.user[key], value)) {
      ops.push({ op: 'set', path: [key], value: structuredClone(value) });
    }
  }
  return ops;
}

export function verifyProfileEdit<T extends object>(current: ProfileEntry<T>, edit: ProfileEdit<T>) {
  const keys = Object.keys(edit) as (keyof T & string)[];
  const readable = current.revision !== undefined && keys.length > 0;
  return {
    // RC.2 may remove the entire override when a set restores the composition base.
    saved: readable && keys.every(key => edit[key] === null
      ? !Object.hasOwn(current.user, key)
      : isDeepStrictEqual(current.user[key] ?? current.base[key], edit[key])),
    effective: readable && keys.every(key => isDeepStrictEqual(current.value[key], edit[key] ?? current.base[key])),
  };
}
