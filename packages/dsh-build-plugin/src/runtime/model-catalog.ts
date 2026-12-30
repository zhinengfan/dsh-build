import type { Context } from '@deepseek-ai/cordis';
import type { ModelSelection } from '@deepseek-ai/dsh-agent';
import { credentialKey, credentialRef } from '@deepseek-ai/dsh-credentials';
import { LlmError, type LlmConfigurableProvider, type LlmModelInfo } from '@deepseek-ai/dsh-llm';
import { t } from '../i18n.js';
import { DEEPSEEK_OFFICIAL_NS, readOfficialKeyRef } from '../login.js';
import { sameModelSelection } from './state.js';

export type ModelIssue = 'removed' | 'unauthorized' | 'unavailable' | 'effort';
export type Capability = 'supported' | 'unsupported' | 'unknown';
export type Effort = { id: string; name: string; description?: string };
export type RouteInfo = { capability: Capability; efforts: Effort[]; defaultEffort?: string; issue?: ModelIssue };
type ProviderModels = { provider: string; models: readonly LlmModelInfo[]; issue?: ModelIssue;
  listed: readonly { id: string }[] | null };

export function modelIssue(error: unknown): ModelIssue {
  const facts = error instanceof LlmError ? error.failure : error;
  const { code, status } = (facts ?? {}) as { code?: string; status?: number };
  if (status === 401 || status === 403) return 'unauthorized';
  switch (code) {
    case 'HTTP_401': case 'HTTP_403': case 'AUTH': case 'ACCOUNT_SIGN_IN_REQUIRED':
    case 'ACCOUNT_TOKEN_INVALID': case 'MISSING_CREDENTIAL': case 'INVALID_CREDENTIAL':
    case 'NO_CREDENTIAL_STORE': return 'unauthorized';
    case 'UNKNOWN_MODEL': case 'MODEL_UNSUPPORTED': case 'NO_ADAPTER': return 'removed';
    case 'UNSUPPORTED_REASONING_EFFORT': return 'effort';
    default: return 'unavailable';
  }
}

export function issueMessage(issue: ModelIssue, model: string): string {
  switch (issue) {
    case 'removed': return t('model.removed', { model });
    case 'unauthorized': return t('model.unauthorized');
    case 'effort': return t('model.effort_removed');
    case 'unavailable': return t('model.capability_unavailable');
  }
}

function failed(issue: ModelIssue): RouteInfo {
  return { capability: 'unknown', efforts: [], issue };
}

/** Exact adapter metadata also drives attachment admission. Missing modalities convey no capability. */
export async function resolveRouteInfo(
  ctx: Context, provider: string, model: string, signal?: AbortSignal,
): Promise<RouteInfo> {
  try {
    const llm = ctx.get('llm');
    if (!llm) return failed('unavailable');
    const info = await llm.resolveModelInfo(provider, model, signal);
    const modes = info.inputModalities;
    return {
      capability: modes === undefined ? 'unknown' : modes.includes('image') ? 'supported' : 'unsupported',
      efforts: (info.reasoning?.efforts ?? []).map(({ id, name, description }) =>
        ({ id, name: name || id, ...(description === undefined ? {} : { description }) })),
      ...(info.reasoning?.defaultEffort !== undefined && { defaultEffort: info.reasoning.defaultEffort }),
    };
  } catch (error) {
    return failed(modelIssue(error));
  }
}

export async function resolveCapability(ctx: Context, provider: string, model: string): Promise<Capability> {
  return (await resolveRouteInfo(ctx, provider, model)).capability;
}

/** Only credential presence crosses this boundary. An empty listing alone does not prove an auth failure. */
async function credentialMissing(ctx: Context, provider: string, route: LlmConfigurableProvider | undefined, empty: boolean) {
  if (empty && provider === 'deepseek-account') return (await ctx.get('deepseekAccount')?.getState())?.status === 'signed-out';
  const settings = ctx.get('settings');
  const credentials = ctx.get('credentials');
  if (empty && provider === 'deepseek-official' && settings && credentials) {
    const { ref } = readOfficialKeyRef({ describe: () => settings.describe({ redactSecrets: true }) }, DEEPSEEK_OFFICIAL_NS);
    if (ref) return !(await credentials.describe(credentialRef(ref))).configured;
  }
  if (!route || (!empty && !route.nativeAuth)) return false;
  if (!settings || !credentials) return !!route.nativeAuth;
  let profile: unknown = settings.describe({ redactSecrets: true }).find(entry => entry.ns === route.settingsNs)?.value;
  for (const key of route.settingsPath) {
    profile = typeof profile === 'object' && profile !== null ? Reflect.get(profile, key) : undefined;
  }
  // listModels already enforces an explicit reference. Never fall back to ambient credentials for it.
  if (profile && typeof profile === 'object' && 'apiKeyEnv' in profile
    && typeof profile.apiKeyEnv === 'string' && profile.apiKeyEnv) {
    return empty && !(await credentials.describe(credentialRef(profile.apiKeyEnv))).configured;
  }
  if (!route.nativeAuth) return false;
  for (const name of route.nativeAuth.env) {
    if ((await credentials.describe(credentialRef(name))).configured) return false;
  }
  return !route.nativeAuth.oauth || !(await credentials.describeRecord(credentialKey('llm-pi-ai', provider))).configured;
}

export function modelDirectory(ctx: Context) {
  const llm = ctx.get('llm');
  if (!llm) throw new Error('LLM service unavailable');
  const routes = new Map((llm.listConfigurableProviders?.() ?? []).map(route => [route.provider, route]));
  return llm.listProviders().map(({ id }) => ({ id, route: routes.get(id) }));
}

type Provider = ReturnType<typeof modelDirectory>[number];

export async function listProviderModels(ctx: Context, { id: provider, route }: Provider): Promise<ProviderModels> {
  // Automatic follows listModels, including a successful empty list. Auth diagnostics
  // can restrict the picker without changing what the host saw in that directory.
  let listed: ProviderModels['listed'] = null;
  try {
    const llm = ctx.get('llm');
    if (!llm) return { provider, models: [], listed, issue: 'unavailable' };
    const models = await llm.listModels(provider);
    listed = models;
    if (await credentialMissing(ctx, provider, route, models.length === 0)) {
      return { provider, models: [], listed, issue: 'unauthorized' };
    }
    if (models.length === 0 && route?.error) return { provider, models, listed, issue: 'unavailable' };
    return { provider, models, listed };
  } catch (error) {
    return { provider, models: [], listed, issue: modelIssue(error) };
  }
}

/**
 * RC.2 listModels has no signal and an adapter can also ignore a supplied signal.
 * Detach obsolete reads from the command or submit lane. Never race a write.
 */
export function waitForModelRead<T>(work: Promise<T>, signal?: AbortSignal): Promise<T> {
  if (!signal) return work;
  return new Promise<T>((resolve, reject) => {
    const cancel = () => reject(signal.reason);
    if (signal.aborted) cancel();
    else signal.addEventListener('abort', cancel, { once: true });
    void work.then(resolve, reject).finally(() => signal.removeEventListener('abort', cancel));
  });
}

/** A route can resolve even after it disappeared from the advertised catalog. Check both. */
export async function readSelectableRoute(ctx: Context, provider: string, model: string, signal?: AbortSignal): Promise<RouteInfo> {
  try {
    const entry = modelDirectory(ctx).find(p => p.id === provider);
    if (!entry) return failed('removed');
    const listing = await waitForModelRead(listProviderModels(ctx, entry), signal);
    if (listing.issue) return failed(listing.issue);
    if (!listing.models.some(m => m.id === model)) return failed('removed');
    signal?.throwIfAborted();
    return await waitForModelRead(resolveRouteInfo(ctx, provider, model, signal), signal);
  } catch (error) {
    return failed(modelIssue(error));
  }
}

async function loadProvider(ctx: Context, entry: Provider, signal: AbortSignal) {
  signal.throwIfAborted();
  const { provider, models, issue, listed } = await listProviderModels(ctx, entry);
  signal.throwIfAborted();
  const rows = await Promise.all(models.map(async ({ id, name, description }) => ({
    provider, id, name, ...(description === undefined ? {} : { description }),
    ...await resolveRouteInfo(ctx, provider, id, signal),
  })));
  return { provider, issue, listed, models: rows };
}

/** A provider notification replaces only that provider's work. Concurrent changes to other
 * providers remain part of the next complete frame, even if their reads are still pending. */
export class ModelCatalog {
  private reads = new Map<string, { controller: AbortController; result: ReturnType<typeof loadProvider> }>();

  read(ctx: Context, changed?: string | null) {
    const entries = modelDirectory(ctx);
    const next = new Map<string, { controller: AbortController; result: ReturnType<typeof loadProvider> }>();
    for (const entry of entries) {
      const existing = this.reads.get(entry.id);
      if (existing && changed !== undefined && changed !== entry.id) {
        next.set(entry.id, existing);
      } else {
        const controller = new AbortController();
        // A listing may synchronously notify its observers. Install the whole frame before loading it.
        const work = Promise.resolve().then(() => loadProvider(ctx, entry, controller.signal));
        const result = waitForModelRead(work, controller.signal)
          .catch(error => ({ provider: entry.id, issue: modelIssue(error), listed: null, models: [] }));
        next.set(entry.id, { controller, result });
      }
    }
    for (const [id, previous] of this.reads) {
      if (next.get(id) !== previous) previous.controller.abort();
    }
    this.reads = next;
    return Promise.all([...next.values()].map(item => item.result));
  }

  /** Share the current provider read with the composer. An aborted panel no longer owns it. */
  async capability(provider: string, model: string): Promise<Capability | undefined> {
    const item = this.reads.get(provider);
    if (!item) return 'unknown';
    const group = await item.result;
    if (item.controller.signal.aborted) return;
    return group.models.find(row => row.id === model)?.capability ?? 'unknown';
  }

  close() {
    for (const read of this.reads.values()) read.controller.abort();
    this.reads.clear();
  }
}

export function currentDefault(ctx: Context): Readonly<ModelSelection> | undefined {
  try {
    return ctx.get('agentDefaultModel')?.currentSelection?.();
  } catch {
    return undefined;
  }
}

/** The editor removes an override when the complete selection equals its inherited base. */
export function confirmedDefault(ctx: Context, selected: ModelSelection): boolean {
  try {
    const current = currentDefault(ctx);
    // The optional RC.2 boot service is not a plugin dependency.
    const editor: { configuration(): {
      entry: { options: { id: string; name: string } };
      override: Record<string, unknown>; inherited: Record<string, unknown>;
    }[] } | undefined = ctx.get('configEditor');
    const rows = editor?.configuration().filter(({ entry }) =>
      entry.options.id === 'agent-default-model' || entry.options.name === '@deepseek-ai/dsh-agent-default-model');
    if (rows?.length !== 1 || !sameModelSelection(current, selected)) return false;
    const { override, inherited } = rows[0]!;
    const saved = Object.keys(override).length ? override : inherited;
    return saved.provider === selected.provider && saved.model === selected.model && saved.reasoningEffort === selected.reasoningEffort;
  } catch {
    return false;
  }
}
