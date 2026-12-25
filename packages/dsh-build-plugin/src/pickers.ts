import { listDiffEntries } from './runtime/diff-catalog.js';
import { DEFAULT_THEME } from "./config/theme.js";
import { settingsViewRevision } from './config/settings-commit.js';
import { normalizeWorkspaceSection } from './config/workspace.js';
import type { AppearanceScopeValues, SettingsFieldPayload } from './config/scopes.js';
import { credentialKey, credentialRef } from '@deepseek-ai/dsh-credentials';
import type { FileReferenceServiceLike } from './runtime/command-attachments.js';
import type { SessionReferenceResolver } from '@deepseek-ai/dsh-session-reference';
import { teardown } from './runtime/teardown.js';
import { activeModelSelectionOf, activeSessionOf, currentLiveEntryOf, type LiveSessionEntry, type RuntimeState, sameModelSelection } from './runtime/state.js';
//! Moved out of `index.ts` (pickers.ts).

import { inputLockSeq } from './runtime/session-startup.js';
import { ResumeNotice, bootstrapSeedSelection, buildResumePickerControlEvent, chatStartEvent, claimOrCreateAgent, createOrResumeAgent, gitInfoCache, newSessionFromCommand, planStartupSession, pushControlNew, pushResumeSearchResults, resolveSessionLineage, resolveStartupScreenModePayload, resolveStartupSessionAtBoot, resumeGuardHint, runResumeSearch, sessionResetEvent } from './runtime/session-startup.js';
import { appendFileSync } from 'node:fs';
import { resolve } from 'node:path';
import type { Context, Logger } from '@deepseek-ai/cordis';
import z from '@deepseek-ai/schemastery';
import { createUserMessage, ToolCallId, type LlmConfigurableProvider } from '@deepseek-ai/dsh-llm';
import { admitEncodedImages } from '@deepseek-ai/dsh-attachment';
import type { Session, SessionEvent, SessionHeader, SessionStore } from '@deepseek-ai/dsh-session';
import { installModelSelection } from '@deepseek-ai/dsh-agent';
import type { Agent, AgentCancelCause, AgentHandle, AgentRegistry, ModelSelection } from '@deepseek-ai/dsh-agent';
import type { AgentDefaultModelConfig } from '@deepseek-ai/dsh-agent-default-model';
import { EventBatcher } from './batcher.js';
import { foldTurnCopyText, PresentationProjector } from './projection.js';
import { attachmentImageLimits, submitWithImages } from './attachments.js';
import type { AdmitEncodedImages, AttachmentStoreLike, ImageLimitsPayload } from './attachments.js';
import { SubmitLane } from './runtime/submit-lane.js';
import { AgentTransitionCoordinator, describeTransitionError } from './runtime/agent-transition.js';
import { SubmissionQueueProjection, messageId } from './runtime/submission-queue.js';
import type { QueueItemKind } from './runtime/submission-queue.js';
import { RESYNC_CONTROL_SEQ } from './types.js';
import type { DisplayWindow, JsonValue, ModelPickerScope, NativeBinding, PluginConfig, PresentationEvent, TuiAction } from './types.js';
import {
  SettingsNamespaceSchema,
  normalizeLanguageSection,
  normalizeSettingsScope,
  normalizeStartupModeSection,
  buildDisplayConfigPayload,
  buildStatusConfigPayload,
  normalizeVisibilityPatch,
  resolveVisibilitySettings,
  legacyVisibilityToDisplayItems,
} from './config/schema.js';
import type { StartupModeSetting } from './config/schema.js';
import {
  displayPresetItems,
  resolveDisplayEffective,
} from './config/display-catalog.js';
import type { DisplayEffective } from './config/display-catalog.js';
import {
  resolveLanguageEffective,
  languageSettingLabel,
  resolveSessionStartupEffective,
  resolveStartupModeEffective,
} from './config/scopes.js';
import { resolveStatusEffective } from './config/status-catalog.js';
import { localeForSetting } from './config/language.js';
import type { LanguageSetting } from './config/language.js';
import { setUiLocale, uiLocale, t } from './i18n.js';
import type { StatusItemId } from './config/status-catalog.js';
import {
  ConfigStore,
  SCOPE_IDS,
  SCOPE_LABELS,
  buildDisplayPickerPayload,
  buildSettingsPickerPayload,
  settingsLabels,
  buildStatusPickerPayload,
} from './config/scopes.js';
import type { DisplayLayer, ScopeId } from './config/scopes.js';
import { loadWorkspaceSettings } from './config/workspace.js';
import { normalizeSessionStartupSection } from './config/schema.js';
import type { SessionStartupLayer, SessionStartupSetting } from './config/schema.js';
import { buildForkPickerPayload } from './fork.js';
import type { ForkSourceSessionLike, ForkTurnPayload } from './fork.js';
import { ToolPresenter } from './tools.js';
import type { ToolRegistryLike } from './tools.js';
import { ApprovalAnswerer } from './approval.js';
import { QuestionBridge } from './questions.js';
import { CommandBridge } from './commands.js';
import type { CommandOutcome, CommandRuntimeLike } from './commands.js';
import { permissionPresetDisplayName } from './commands.js';
import { GitInfoCache } from './runtime/git-info.js';
import { RuntimeSnapshotBuilder, RUNNING_JOB_STATUSES } from './runtime/snapshot.js';
import type { JobsLike, ProjectionsLike, SessionLike } from './runtime/snapshot.js';
import { durableTurnBlocksSwitch, evaluateResumeGuard } from './runtime/resume-guard.js';
import {
  isCurrentResumeSearch,
  toResumeSearchItems,
} from './runtime/resume-search.js';
import type { ResumeSearchItem } from './runtime/resume-search.js';
import { WorkSurfaceBridge } from './runtime/work-surfaces.js';
import type { JobsSurface, SessionQuerySurface, SubagentSurface } from './runtime/work-surfaces.js';

function pickerSavedLayers(state: RuntimeState) {
  const store = currentLiveEntryOf(state)?.configStore;
  let user;
  let projectSection;
  try {
    user = store?.readSavedUserSettings();
  } catch {}
  try {
    projectSection = store?.readProjectSection();
  } catch {}
  return {
    store,
    user,
    project: normalizeWorkspaceSection(projectSection),
    sections: { user: user?.raw, project: projectSection },
  };
}

function appearanceExplicit(section: Record<string, unknown> | undefined, kind: 'display' | 'status'): JsonValue {
  const keys = kind === 'display' ? ['display', 'showTool', 'showThinking', 'showTurn', 'showStep'] : ['status'];
  const selected = Object.fromEntries(keys.map(key => [key, section?.[key]]));
  return JSON.parse(JSON.stringify(selected));
}

export function buildDisplayPickerControlEvent(state: RuntimeState, projection = false): PresentationEvent {
  const { store, user, project, sections } = pickerSavedLayers(state);
  const current = state.displayEffective ?? { preset: 'default', items: displayPresetItems('default') };
  const payload = buildDisplayPickerPayload(current);
  if (store) {
    const userLayer = user?.resolved.displayPatch ?? {};
    const projectLayer = project.display ?? {};
    const userValue = resolveDisplayEffective([userLayer]);
    const projectValue = resolveDisplayEffective([userLayer, projectLayer]);
    payload.scopeValues = {
      session: { ...current, explicit: appearanceExplicit(store.explicitSessionAppearance(), 'display') },
      ...(user && { user: { ...userValue, explicit: appearanceExplicit(sections.user, 'display') } }),
      ...(sections.project && { project: { ...projectValue, explicit: appearanceExplicit(sections.project, 'display') } }),
    };
    payload.revision = settingsViewRevision(store, 'display', projection);
  }
  return { seq: RESYNC_CONTROL_SEQ, kind: 'display_picker', payload: { ...payload, projection }, control: true };
}

/**
 * （七）: 构造 `settings_picker` 控制事件（`/settings`
 * 的数据面）。首次打开建立设置修订号，保存结算时推进。重开只读取当前修订号，
 * 普通编辑使用显式字段基线；默认预设选择器单独核对打开请求的面板修订号。
 */

export function buildSettingsPickerControlEvent(
  state: RuntimeState,
  notice?: ResumeNotice,
  projection = false,
): PresentationEvent {
  if (!projection && state.settingsRevision === 0) state.settingsRevision = 1;
  const { store, user, project, sections } = pickerSavedLayers(state);
  const explicit = normalizeSettingsScope(user?.raw);
  const resolved = user?.resolved ?? explicit;
  const byScope = (
    userValue: string | boolean | undefined,
    fallback: string | boolean,
    projectValue?: string,
    session?: { value: string; explicit?: string; source?: SettingsFieldPayload['source'] },
  ): SettingsFieldPayload['scopeValues'] => {
    const userSource = userValue === undefined ? 'default' : 'user';
    return {
      ...(user && { user: { value: fallback, explicit: userValue ?? null, source: userSource, ...(userValue === undefined && { inherited: true }) } }),
      ...(sections.project && { project: projectValue === undefined
        ? { value: fallback, explicit: null, source: userSource, inherited: true }
        : { value: projectValue, explicit: projectValue, source: 'project' } }),
      ...(session && { session: { value: session.value, explicit: session.explicit ?? null,
        source: session.source, ...(session.explicit === undefined && { inherited: true }) } }),
    };
  };
  const present = byScope(
    typeof user?.raw?.presentEnabled === 'boolean' ? user.raw.presentEnabled : undefined,
    user?.presentEnabled ?? true,
  );
  const session = store?.explicitSessionScalars();
  const payload = buildSettingsPickerPayload({
    values: {
      language: state.languageEffective ?? 'system',
      theme: state.themeEffective ?? DEFAULT_THEME,
      startupMode: state.startupModeEffective ?? 'fullscreen',
      sessionStartup: state.sessionStartupEffective ?? 'claim',
      jobOutputThrottle: state.jobOutputThrottleEffective ?? '1s',
      ...(state.presentEnabled === undefined ? {} : { presentEnabled: state.presentEnabled }),
    },
    sources: store?.current?.sources,
    scopeValues: {
      language: byScope(explicit.languagePatch.language, resolved.languagePatch.language ?? "system", project?.language, { value: state.languageEffective ?? 'system', explicit: session?.language, source: store?.current?.sources.language }),
      theme: byScope(explicit.theme, resolved.theme ?? DEFAULT_THEME, project?.theme, { value: state.themeEffective ?? DEFAULT_THEME, explicit: session?.theme, source: store?.current?.sources.theme }),
      startupMode: byScope(explicit.startupModePatch.startupMode, resolved.startupModePatch.startupMode ?? "fullscreen", project?.startupMode),
      sessionStartup: byScope(explicit.sessionStartupPatch.sessionStartup, resolved.sessionStartupPatch.sessionStartup ?? "claim", project?.sessionStartup),
      jobOutputThrottle: byScope(explicit.jobOutputThrottlePatch.jobOutputThrottle, resolved.jobOutputThrottlePatch.jobOutputThrottle ?? "1s", project?.jobOutputThrottle, { value: state.jobOutputThrottleEffective ?? '1s', explicit: session?.jobOutputThrottle, source: store?.current?.sources.jobOutputThrottle }),
      presentEnabled: { user: present?.user },
    },
    scope: state.settingsScope,
    revision: state.settingsRevision,
    scopes: SCOPE_IDS,
    ...(notice === undefined ? {} : { notice }),
  });
  payload.fields.push({ id: 'presetDefault', label: t('preset.settings'), labels: settingsLabels('preset.settings'), kind: 'action', value: '', saveScope: 'user' });
  payload.fields.push(
    { id: 'display', label: t('settings.display'), labels: settingsLabels('settings.display'), kind: 'action', value: '' },
    { id: 'status', label: t('settings.status'), labels: settingsLabels('settings.status'), kind: 'action', value: '' },
  );
  return { seq: RESYNC_CONTROL_SEQ, kind: 'settings_picker', payload: { ...payload, systemLocale: localeForSetting('system'), ...(projection ? { projection: true } : {}) }, control: true };
}

export function pushConfigSettlement(state: RuntimeState, origin: { sessionId: string; generation: number }, settlement: {
  requestId: string;
  saved: Partial<Record<ScopeId, Record<string, string | boolean>>>;
  unverified?: Partial<Record<ScopeId, Record<string, string | boolean>>>;
  text: string;
  compact?: string;
  outcome: 'success' | 'warning' | 'error';
  pending: boolean;
  waitingScope?: ScopeId;
}): void {
  if (state.disposed || !state.tuiReady) return;
  pushControlNew(state, {
    seq: RESYNC_CONTROL_SEQ, kind: 'config_save_result', control: true, sessionId: origin.sessionId,
    payload: { ...origin, ...settlement },
  });
}

export function refreshConfigSurface(state: RuntimeState, surface: import('./types.js').ConfigSurface): void {
  if (state.disposed || !state.tuiReady) return;
  // Projections describe the visible window, even if the receipt belongs to a
  // background source. A closed picker consumes projections without opening.
  if (surface === 'settings') state.settingsRevision += 1;
  const event = surface === 'settings' ? buildSettingsPickerControlEvent(state, undefined, true)
    : surface === 'display' ? buildDisplayPickerControlEvent(state, true)
    : buildStatusPickerControlEvent(state, true);
  pushControlNew(state, event);
}

export function projectSettingsPicker(state: RuntimeState): void {
  if (state.disposed || !state.tuiReady) return;
  if (state.settingsRevision !== 0) pushControlNew(state, buildSettingsPickerControlEvent(state, undefined, true));
  const store = currentLiveEntryOf(state)?.configStore;
  if (store && settingsViewRevision(store, 'display', true) !== undefined) {
    pushControlNew(state, buildDisplayPickerControlEvent(state, true));
  }
  if (store && settingsViewRevision(store, 'status', true) !== undefined) {
    pushControlNew(state, buildStatusPickerControlEvent(state, true));
  }
}

/** 构造 `status_picker` 控制事件（读取当前 effective 状态行条目）。 */

export function buildStatusPickerControlEvent(state: RuntimeState, projection = false): PresentationEvent {
  const { store, user, project, sections } = pickerSavedLayers(state);
  const current = state.statusEffective ?? resolveStatusEffective([]);
  const payload = buildStatusPickerPayload(current);
  if (store) {
    const userLayer = user?.resolved.statusPatch ?? {};
    const projectLayer = project.status ?? {};
    const userValue = resolveStatusEffective([userLayer]);
    const projectValue = resolveStatusEffective([userLayer, projectLayer]);
    const scopeValues: AppearanceScopeValues = {
      session: { items: current, explicit: appearanceExplicit(store.explicitSessionAppearance(), 'status') },
      ...(user && { user: { items: userValue, explicit: appearanceExplicit(sections.user, 'status') } }),
      ...(sections.project && { project: { items: projectValue, explicit: appearanceExplicit(sections.project, 'status') } }),
    };
    payload.scopeValues = scopeValues;
    payload.revision = settingsViewRevision(store, 'status', projection);
  }
  return { seq: RESYNC_CONTROL_SEQ, kind: 'status_picker', payload: { ...payload, projection }, control: true };
}

/**
 * `/usage` 只读面板：只请求打开面板，载荷为空。面板直接读取 live
 * `status_snapshot`（单一事实源），TS 不另发统计快照。
 */
export function buildUsageControlEvent(_state: RuntimeState): PresentationEvent {
  return {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'usage',
    payload: {} as JsonValue,
    control: true,
  };
}

/** 每个已结束回合都包含其 `turn/end`，确认时再核对来源与截点。 */
export function buildRewindPickerControlEvent(state: RuntimeState): PresentationEvent {
  return {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'rewind_picker',
    payload: buildForkPickerPayload(activeSessionOf(state) as ForkSourceSessionLike | null) as unknown as JsonValue,
    control: true,
  };
}

/**
 * bare `/jump` control event. No target/pre-fill; the Rust picker folds
 * rows from its own turn anchors, previews locally and confirms with zero
 * TuiAction (Session Log untouched).
 */
export function buildJumpPickerControlEvent(_state: RuntimeState): PresentationEvent {
  return {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'jump_picker',
    payload: {} as JsonValue,
    control: true,
  };
}

/**
 * The live session id, read off the runtime state (presentation identity only —
 * no Context/service objects leave the plugin).
 */

/** 徽标/快照的 live 权限事实：`preset` 恒在（`current(session)` 全值域）；
 * `sandbox`/`name` 尽力折出（缺省 = 该面不可用，逐项降级）。 */
export interface CurrentPermissionFact {
  preset: string;
  sandbox?: string;
  /** 宿主 `optionOf(preset).name` 透传（未映射第三方贡献预设的徽标与列表面一致）。 */
  name?: string;
}

/**
 * current 现读与沙箱判定解耦。宿主 `resolve(name)` 对
 * derived `custom`（非配置、非 live auto）**必抛**（装机
 * dsh-permission-presets lib/index.js:313）——旧实现把它当整体失败，custom
 * 会话的徽标整段消失。现在：`current(session)` 有值即出事实（custom 直接以
 * currentValue 呈现）；沙箱独立取——可解析 preset 经 `resolve`，custom/
 * 未知名落在 catch（合法路径，非失败），沙箱缺省由消费方逐项降级。官方
 * `optionOf` 名透传（徽标与列表面同源）。
 */
export function computeCurrentPermission(
  ctx: Context,
  state: RuntimeState,
  session: Session | null = activeSessionOf(state),
): CurrentPermissionFact | null {
  const pp = ctx.get('permissionPresets') as
    | {
        current(s: Session): string;
        resolve(n: string): { sandbox?: string };
        optionOf?(n: string): { name?: string };
      }
    | undefined;
  if (pp === undefined || session === null || typeof pp.current !== 'function') return null;
  let preset: string;
  try {
    preset = pp.current(session);
  } catch {
    // current 需要 Session 本体；读不到 → 无事实。
    return null;
  }
  const fact: CurrentPermissionFact = { preset };
  try {
    const sandbox = pp.resolve(preset)?.sandbox;
    if (typeof sandbox === 'string') fact.sandbox = sandbox;
  } catch {
    // derived `custom` / 未配置名：resolve 抛错是宿主合同内的合法路径
    //（不是失败）——沙箱缺省，徽标仍以 currentValue 呈现。
  }
  try {
    const name = pp.optionOf?.(preset)?.name;
    if (typeof name === 'string' && name.length > 0) fact.name = name;
  } catch {
    // optionOf 对目录外的名字也可能抛：同上，缺名回退本地映射/原始键。
  }
  return fact;
}

/**
 * 当前模型图片能力探测（composer gate 数据源）。经官方 llm seam
 * resolveModelInfo 读 inputModalities；缺失 / 异常一律 'unknown'（不阻断）。
 */

export async function resolveCapability(ctx: Context, provider: string, model: string): Promise<'supported' | 'unsupported' | 'unknown'> {
  const llm = ctx.get('llm') as
    | { resolveModelInfo?(p: string, m: string, s?: AbortSignal): Promise<{ inputModalities?: readonly string[] }> }
    | undefined;
  if (llm === undefined || typeof llm.resolveModelInfo !== 'function') return 'unknown';
  try {
    const info = await llm.resolveModelInfo(provider, model, new AbortController().signal);
    const mods = info.inputModalities;
    if (mods === undefined) return 'unknown';
    return mods.includes('image') ? 'supported' : 'unsupported';
  } catch {
    return 'unknown';
  }
}

/** `model_detail` 控制 payload（current 精确路由 + capability + revision）。 */

function buildModelDetailPayload(
  state: RuntimeState,
  entry: LiveSessionEntry,
  provider: string,
  model: string,
  capability: 'supported' | 'unsupported' | 'unknown',
): Record<string, JsonValue> {
  const selection = entry.handle.agent.model.current();
  // The detail describes one exact route. The selection may have advanced in
  // this same window while capability was resolving; never attach the new
  // effort to the old route.
  const reasoningEffort = selection !== undefined && selection.provider === provider && selection.model === model
    ? selection.reasoningEffort
    : undefined;
  const p: Record<string, JsonValue> = { provider, model, capability, revision: state.modelCatalogRevision };
  if (reasoningEffort !== undefined) p.reasoningEffort = reasoningEffort;
  return p;
}

/** 推送 `model_detail`（先探测 capability，再推 control 事件）。 */

export async function pushModelDetail(ctx: Context, state: RuntimeState, provider: string, model: string): Promise<void> {
  // switch-hardening：capability 探测是真实 await；期间可能发生
  // 进程内切换或失败 rollback。旧窗口的迟到结果不得以新窗口地址投屏，也
  // 不得在 push 之后再丢弃（先核对再产生任何呈现副作用）。
  const owned = captureSurfaceOwnership(state);
  const capability = await resolveCapability(ctx, provider, model);
  if (!surfaceOwnershipHeld(state, owned) || owned.entry === null) return;
  const current = owned.entry.handle.agent.model.current();
  if (current?.provider !== provider || current.model !== model) return;
  pushControlNew(state, {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'model_detail',
    payload: buildModelDetailPayload(state, owned.entry, provider, model, capability),
    control: true,
  });
}

/** Capture the displayed Agent before an asynchronous model query. */
export function captureSurfaceOwnership(state: RuntimeState) {
  const entry = currentLiveEntryOf(state);
  return { entry, handle: entry?.handle, generation: state.transitionCoordinator.generation };
}

export function surfaceOwnershipHeld(state: RuntimeState, owned: ReturnType<typeof captureSurfaceOwnership>): boolean {
  const entry = currentLiveEntryOf(state);
  return !state.disposed && entry === owned.entry && entry?.handle === owned.handle
    && state.transitionCoordinator.generation === owned.generation;
}

/**
 * LLM 能力面的只读折取 helper —— 精确 provider/model 的
 * reasoning efforts 枚举（`resolveModelInfo.reasoning.efforts` 的 id 列表）。
 * 服务缺失/失败返回 null（调用方 fail-closed，不猜测）；目录外模型同样可查
 * （resolveModelInfo 独立于 advisory catalog，不做路由校验）。
 */

export async function resolveRouteInfo(ctx: Context, provider: string, model: string) {
  const llm = ctx.get('llm');
  if (llm === undefined || typeof llm.resolveModelInfo !== 'function') return null;
  try {
    return await llm.resolveModelInfo(provider, model, new AbortController().signal);
  } catch {
    return null;
  }
}

/**
 * `/model` 无参扁平列表事件（取代 providers 阶段事件
 * 三阶段合同由 flat+reasoning 两态取代）。全目录条目单列
 * （`LlmModelInfo` 自带 provider，保留为行元数据），catalog revision 自增
 * （旧 apply 凭 revision 拒绝），current 从当前 Agent 读。listModels 逐
 * provider 串行取全量；服务缺失/失败/空目录 → command_result（不开浮层）。
 */

async function nativeModelCredentialAvailable(
  ctx: Context,
  route: LlmConfigurableProvider,
): Promise<boolean> {
  const native = route.nativeAuth;
  if (native === undefined) return true;
  const settings = ctx.get('settings');
  const credentials = ctx.get('credentials');
  if (settings === undefined || credentials === undefined) return false;
  let profile: unknown = settings.describe({ redactSecrets: true })
    .find(entry => entry.ns === route.settingsNs)?.value;
  for (const key of route.settingsPath) {
    profile = typeof profile === 'object' && profile !== null ? Reflect.get(profile, key) : undefined;
  }
  // Explicit references are enforced by the adapter's listModels. Only
  // provider-native authentication needs this complementary check.
  if (profile !== null && typeof profile === 'object' && 'apiKeyEnv' in profile
    && typeof profile.apiKeyEnv === 'string' && profile.apiKeyEnv.length > 0) return true;
  for (const name of native.env) {
    if ((await credentials.describe(credentialRef(name))).configured) return true;
  }
  return native.oauth && (await credentials.describeRecord(credentialKey('llm-pi-ai', route.provider))).configured;
}

export async function buildModelPickerFlatEvent(ctx: Context, state: RuntimeState): Promise<PresentationEvent> {
  const llm = ctx.get('llm');
  state.modelCatalogRevision += 1;
  if (llm === undefined || typeof llm.listModels !== 'function') {
    return {
      seq: RESYNC_CONTROL_SEQ,
      kind: 'command_result',
      payload: { text: t('model.unavailable'), outcome: 'error' },
      control: true,
    };
  }
  try {
    const revision = state.modelCatalogRevision;
    const providers = llm.listProviders?.() ?? [];
    const directory = new Map((llm.listConfigurableProviders?.() ?? []).map(route => [route.provider, route]));
    const listModels = llm.listModels.bind(llm);
    const catalog = await Promise.allSettled(providers.map(async ({ id }) => {
      const route = directory.get(id);
      if (route !== undefined && !await nativeModelCredentialAvailable(ctx, route)) return [];
      return (await listModels(id)).map(model => ({
        provider: model.provider ?? id,
        id: model.id,
        name: model.name,
        ...(model.description === undefined ? {} : { description: model.description }),
      }));
    }));
    const models = catalog.flatMap(result => result.status === 'fulfilled' ? result.value : []);
    const failure = catalog.find(result => result.status === 'rejected');
    if (models.length === 0 && failure !== undefined) throw failure.reason;
    if (models.length === 0) {
      return {
        seq: RESYNC_CONTROL_SEQ,
        kind: 'command_result',
        payload: { text: t('model.catalog_empty'), outcome: 'warning' },
        control: true,
      };
    }
    return {
      seq: RESYNC_CONTROL_SEQ,
      kind: 'model_picker',
      payload: {
        stage: 'flat',
        revision,
        models,
        current: { ...activeModelSelectionOf(state) },
        ...(state.sideParent ? { sessionOnly: true } : { saved: { ...ctx.get('agentDefaultModel')?.currentSelection?.() } }),
      } as unknown as JsonValue,
      control: true,
    };
  } catch (e) {
    return {
      seq: RESYNC_CONTROL_SEQ,
      kind: 'command_result',
      payload: { text: t('model.list_failed', { error: e instanceof Error ? e.message : String(e) }), outcome: 'error' },
      control: true,
    };
  }
}

export function pushModelPickerResult(
  state: RuntimeState,
  result:
    | { stage: 'failed'; requestId: string; text?: string; outcome?: 'warning' | 'error' }
    | { stage: 'resolved'; requestId: string; provider: string; model: string; revision: number }
    | {
        stage: 'reasoning';
        requestId?: string;
        provider: string;
        model: string;
        revision: number;
        scope: ModelPickerScope;
        efforts: readonly { id: string; name: string; description?: string }[];
        saved?: Readonly<ModelSelection>;
      },
): void {
  pushControlNew(state, {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'model_picker',
    payload: result.stage === 'reasoning'
      ? { ...result, efforts: result.efforts.map(effort => ({ ...effort })), current: { ...activeModelSelectionOf(state) }, ...(state.sideParent ? { sessionOnly: true } : { saved: { ...result.saved } }) }
      : result,
    control: true,
  });
}

/**
 * （数据面）：`/permission` picker 事件 —— 数据源从
 * `pp.names` 静态快照改为进程级 `catalog()` 实时内容（`options` contribution
 * 序，含 live `auto`；条件性预设按 catalog 在场/缺席两态，不做名字静态推导），
 * 载荷携带 `defaultPreset` 供 Rust 标记默认项。`revision` 改挂
 * `permissionCatalogRevision`（catalog 代际：每次构建自增 + catalog-changed
 * 时随环重推推进）—— Rust 危险确认门的「确认瞬间重验」以它对照环的新旧。
 * 每项 sandbox/approval 仍经官方 `resolve` 折出（危险确认门的判定依据）；
 * 显示名经 `permissionPresetDisplayName` 本地化（zh 表含 `auto`）。服务缺失
 * （当前组合不提供权限控制）→ command_result 说明，不崩。（export 供测试面。）
 */

export function buildPermissionPickerEvent(ctx: Context, state: RuntimeState): PresentationEvent {
  const pp = ctx.get('permissionPresets') as
    | {
        catalog(): {
          options: { value: string; name: string; description?: string }[];
          defaultOptions: unknown[];
          defaultPreset: string;
        };
        resolve(n: string): { sandbox?: string; approval?: string } | undefined;
        current(s: Session): string;
        optionOf(n: string): { value: string; name: string; description?: string };
      }
    | undefined;
  const session = activeSessionOf(state);
  if (pp === undefined || session === null || typeof pp.catalog !== 'function') {
    return {
      seq: RESYNC_CONTROL_SEQ,
      kind: 'command_result',
      payload: { text: t('permission.unavailable'), outcome: 'warning' },
      control: true,
    };
  }
  // catalog 代际自增：本次推送即是 Rust 可见的最新目录（picker 与环共用同一
  // 计数器，Rust 确认门据此判「确认面落后于最新目录」）。
  state.permissionCatalogRevision += 1;
  const catalog = pp.catalog();
  const options = catalog.options.map((o) => {
    const spec = (() => {
      try {
        return pp.resolve(o.value);
      } catch {
        return undefined;
      }
    })();
    const r: Record<string, JsonValue> = {
      value: o.value,
      name: permissionPresetDisplayName(o.value, o.name),
    };
    if (o.description !== undefined) r.description = o.description;
    if (spec?.sandbox !== undefined) r.sandbox = spec.sandbox;
    if (spec?.approval !== undefined) r.approval = spec.approval;
    return r;
  });
  let currentValue = 'custom';
  try {
    // `current(session)` 需要 Session 本体；传事件数组会抛错
    // 降级 'custom'。
    currentValue = pp.current(session);
  } catch {
    currentValue = 'custom';
  }
  // 镜像 DSH 官方 selectFor —— 当前值若是 derived not-a-preset
  // 状态 `custom`，追加官方 optionOf(CUSTOM_PRESET)（标记 selectable: false，
  // 仅展示为当前值、不是切换目标）；Rust 光标移动跳过、Enter 不 emit 命令
  // （没有第二套权限系统，写入仍只走官方 /permission 路径）。
  if (currentValue === 'custom' && !options.some((o) => o.value === 'custom')) {
    const custom = pp.optionOf('custom');
    const r: Record<string, JsonValue> = {
      value: custom.value,
      name: permissionPresetDisplayName(custom.value, custom.name),
      selectable: false,
    };
    if (custom.description !== undefined) r.description = custom.description;
    options.push(r);
  }
  return {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'permission_picker',
    payload: {
      revision: state.permissionCatalogRevision,
      options,
      currentValue,
      defaultPreset: catalog.defaultPreset,
    } as unknown as JsonValue,
    control: true,
  };
}

/**
 * `permission_presets` 环数据面事件 —— 与 picker
 * 载荷同形但**不开浮层**，Rust Shift+Tab 权限循环由此运行时构建环（起
 * 数据源是 catalog() 实时内容；跳 custom；危险预设受确认面保护）。服务缺失
 * （当前组合不提供权限控制）返回 null：环不可用，静默跳过（区别于 picker
 * 的显式 command_result 说明——启动数据面不打扰）。（export 供测试面。）
 */

export function buildPermissionPresetsEvent(ctx: Context, state: RuntimeState): PresentationEvent | null {
  const picker = buildPermissionPickerEvent(ctx, state);
  if (picker.kind !== 'permission_picker') return null;
  return { ...picker, kind: 'permission_presets' };
}

/**
 * `permission-presets/catalog-changed` 的即时刷新面 ——
 * 环数据面重推（Rust 下一轮 Shift+Tab 停靠点正确 + 危险确认门的 catalog
 * 代际推进）+ 快照刷新（composer 常驻徽标在一个事件循环内跟随；catalog
 * 收缩/扩张可能改变 `current` 的解析结果，如 live auto 撤销后落回 preset/
 * custom）。服务缺席静默跳过（启动数据面不打扰）。tuiReady 前（启动 picker
 * TUI 阶段）不推——与 pushControlNew 的 ready 门控一致。
 */

export function refreshPermissionCatalogSurfaces(ctx: Context, state: RuntimeState): void {
  if (state.disposed || !state.tuiReady) return;
  const presets = buildPermissionPresetsEvent(ctx, state);
  if (presets !== null) pushControlNew(state, presets);
  void currentLiveEntryOf(state)?.snapshotBuilder?.refresh();
}

/** The read-only Session surface used by the resync product path. */

export function buildResyncEvent(
  session: SessionSnapshotSource,
  tools: ToolPresenter | null,
  { window, fromSeq, origin }: { window: DisplayWindow; fromSeq: number; origin: 'rust-request' | 'host-gap' },
): PresentationEvent {
  const log = session.snapshotEvents();
  const snapshot = new PresentationProjector(window.sessionId, session)
    // Send the complete folded snapshot. Rust chooses the earliest safe
    // suffix using the highest seq it actually applied; a bounded ingress may
    // have accepted an earlier queued prefix that the model has not seen yet.
    .fold(log, tools ?? undefined);
  return {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'resync',
    sessionId: window.sessionId,
    payload: {
      ...window,
      origin,
      fromSeq,
      // Only the immutable log read proves coverage.
      lastSeq: log.at(-1)?.seq ?? 0,
      events: snapshot as unknown as JsonValue,
    },
    control: true,
  };
}

/**
 * Full ordered teardown, then request the launcher-provided app exit. The exit
 * code is the durability verdict: 0 only when every owned session's public
 * flush participated; 1 when flush failed, did not participate, or coverage
 * was unproven. A second quit while the first is still running joins the same
 * teardown promise, so it can never exit 0 ahead of the flush.
 */

export function requestQuit(ctx: Context, state: RuntimeState, logger: Logger): void {
  void teardown(state, { kind: 'user' }, logger)
    .then((result) => {
      const exit = ctx.get('appExit') as ((code?: number) => void) | undefined;
      if (typeof exit !== 'function') {
        logger.info('[dsh-build-tui] no appExit provider; tree stays alive until SIGINT/SIGTERM');
        return;
      }
      if (!result.ok) {
        logger.error(`[dsh-build-tui] quit with unproven session durability: ${result.failures.join('; ')}`);
      }
      exit(result.ok ? 0 : 1);
    })
    .catch((error) => {
      const exit = ctx.get('appExit') as ((code?: number) => void) | undefined;
      logger.error(`[dsh-build-tui] teardown crashed: ${error instanceof Error ? error.message : String(error)}`);
      if (typeof exit === 'function') exit(1);
    });
}

interface ReferenceSessionList {
  listSessions(signal: AbortSignal): Promise<readonly {
    header: { id: string; origin?: string; parentSession?: string };
  }[]>;
}

export function requestFileReferences(
  ctx: Context,
  state: RuntimeState,
  logger: Logger,
  query: string,
  revision: number,
  sessionId?: string,
  pathOnly: boolean | 'diff-path' = false,
): void {
  const entry = currentLiveEntryOf(state);
  const agent = entry?.handle.agent;
  if (entry === null || agent === undefined || state.inputStopped
      || (sessionId !== undefined && sessionId !== agent.session.id)) return;
  entry.fileReferenceQuery?.controller.abort();
  const controller = new AbortController();
  const { signal } = controller;
  const queryRef = { revision, controller };
  entry.fileReferenceQuery = queryRef;
  queryFileReferences(ctx, logger, agent, query, revision, pathOnly, signal, event => {
    if (!state.inputStopped && currentLiveEntryOf(state) === entry && entry.handle.agent === agent) {
      pushControlNew(state, event);
    }
  });
}

export function queryFileReferences(
  ctx: Context, logger: Logger, agent: Agent, query: string, revision: number, pathOnly: boolean | 'diff-path',
  signal: AbortSignal, deliver: (event: PresentationEvent) => void,
): void {
  const scope = agent.ctx ?? ctx;
  const fileService = scope.get('fileReferences') as FileReferenceServiceLike | undefined;
  const sessionService = pathOnly ? undefined : scope.get('sessionReferenceResolver') as SessionReferenceResolver | undefined;
  const sessionQuery = pathOnly ? undefined : scope.get('sessionQuery') as ReferenceSessionList | undefined;
  const diff = pathOnly === 'diff-path';
  const cwd = diff ? scope.get('workingDirectory')?.get(agent.session) ?? process.cwd() : undefined;
  if (!diff && fileService === undefined && sessionService === undefined) {
    deliver({
      seq: RESYNC_CONTROL_SEQ, kind: 'file_reference_results',
      payload: { revision, query, candidates: [], unavailable: true }, control: true,
    });
    return;
  }
  const result = Promise.allSettled([
    (async () => fileService?.list(agent, query, signal))(),
    (async () => sessionService?.remoteExportCandidates(agent, query, signal))(),
    (async () => sessionQuery?.listSessions(signal))(),
    cwd ? listDiffEntries(agent.session, cwd, false, signal) : undefined,
  ] as const);
  void result.then(([files, sessions, listing, catalog]) => {
    if (signal.aborted) return;
    for (const outcome of [files, sessions, listing, catalog]) {
      if (outcome.status === 'rejected') logger.warn('[dsh-build-tui] reference lookup failed');
    }
    const changed = (catalog.status === 'fulfilled' ? catalog.value?.entries ?? [] : [])
      .filter(entry => entry.path.toLowerCase().includes(query.toLowerCase())
        || entry.display.toLowerCase().includes(query.toLowerCase()))
      .map(({ path, status, added, deleted }) => ({ kind: 'file', path, badge: status + ' +' + added + ' -' + deleted }));
    const paths = new Set(changed.map(entry => resolve(cwd!, entry.path)));
    const references = files.status === 'fulfilled' ? files.value ?? [] : [];
    const records = listing.status === 'fulfilled' ? listing.value : undefined;
    const childIds = new Set(records?.filter(({ header }) =>
      header.origin === 'subagent' && header.parentSession === agent.session.id).map(({ header }) => header.id));
    const mentions = (sessions.status === 'fulfilled' ? sessions.value ?? [] : []).map(candidate => ({
      kind: childIds.has(candidate.sessionId) ? 'subagent' : 'session',
      label: candidate.displayTitle ?? candidate.label,
      mention: candidate.mention,
    }));
    deliver({
      seq: RESYNC_CONTROL_SEQ,
      kind: 'file_reference_results',
      payload: {
        revision, query,
        candidates: [
          ...changed,
          ...(cwd ? references.filter(file => !paths.has(resolve(cwd, file.path))) : references),
          ...mentions.filter(candidate => candidate.kind === 'subagent'),
          ...mentions.filter(candidate => candidate.kind === 'session'),
        ],
        ...(!changed.length && (files.status === 'rejected' || fileService === undefined)
          && (sessions.status === 'rejected' || sessionService === undefined) ? { unavailable: true } : {}),
      },
      control: true,
    });
  });
}

/** Route one TuiAction from the Rust TUI into Cordis/DSH. Exported for the
 * submit-lane ordering tests (the wiring itself is pinned — a detached image
 * admission that overtakes a later text submit is exactly the defect). */

interface SessionSnapshotSource {
  snapshotEvents(): readonly SessionEvent[];
  seq: number;
}

/** Build a control-plane snapshot suffix from the sole authoritative Session
 * Log. This is used both for JS firehose gaps and Rust ingress overflow. */
