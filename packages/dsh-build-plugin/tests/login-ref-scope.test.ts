/**
 * 面范围闭环（12a/12b 的登出半边 + `/logout` 接线）：
 *
 * - 12a：构造「profile 已有 `apiKeyEnv`、引用有效、无 record」的 provider，
 *   断言它出现在登出列表里且 `/logout`（带参与列表 Enter 两条路）删掉的是
 *   那个引用（unset 目标断言）；「引用有效」时 `/login` 给中性提示且不写
 *   record—— / 起走**真实桥** key 臂（引用已配置 → 零题零写的中性
 *   现状反馈），不再以旧 unsupported 假体的绿色冒充证明。
 * - 12b：`/logout deepseek` 的四行来源矩阵逐行断言（env 不写并回报 / file
 *   unset 后重解析 / `.env` 补位报新来源且不称成功 / configured:false 中性
 *   提示「当前没有该凭据」——官方行恒在列才可达该格）。
 * - `/logout <provider>` 命中多目标（pi-ai deepseek record 行 + 官方行）先
 *   列出让用户选，绝不猜（13e 的登出面）。
 * - logout listing 的 Enter（login-select）经 CommandBridge.loginListingMode
 *   路由进登出执行器；login listing 的 Enter 仍路由 loginBegin。
 *
 * 假 settings/credentials 语义复刻同 logout-profile.test.ts（宿主 dsh-settings
 * / dsh-credentials-local 实测面）；命令面 harness 同 login-commands.test.ts。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Context, Logger } from '@deepseek-ai/cordis';

import { handleAction } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { CommandBridge } from '../src/commands.js';
import type { CommandBridgeOptions, CommandRuntimeLike } from '../src/commands.js';
import { setUiLocale, t } from '../src/i18n.js';
import { buildLoginListingEvent, buildLoginRows, buildLoginUnavailableEvent, loginRowFromRowId } from '../src/login.js';
import type { LoginCredentialsSeam, LoginSettingsSeam, LoginSurfaceContext } from '../src/login.js';
import { LoginBridge } from '../src/login-bridge.js';
import { LoginProfileEnabler } from '../src/login-profile.js';
import type { LoginProfileSettingsSeam } from '../src/login-profile.js';
import { buildLogoutListingEvent, buildLogoutTargets, buildLogoutUnreadableEvent, LogoutTargetsUnreadableError, runLogout } from '../src/login-logout.js';
import type { LogoutCredentialsSeam, LogoutSettingsSeam } from '../src/login-logout.js';
import { SubmitLane } from '../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../src/runtime/submission-queue.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import { RESYNC_CONTROL_SEQ } from '../src/types.js';
import type { JsonValue, NativeBinding, PluginConfig, PresentationEvent, TuiAction } from '../src/types.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

setUiLocale('zh');

const ZHIPU_REF = 'ZHIPU_API_KEY';
const DEEPSEEK_REF = 'DEEPSEEK_API_KEY';
const ZHIPU_ROW_ID = 'zhipu:llm-pi-ai:zhipu:';
const OFFICIAL_ROW_ID = 'deepseek:llm-deepseek:official:';

const CONFLICT = Object.assign(new Error('probe: settings changed elsewhere'), { code: 'SETTINGS_CONFLICT' });

type Json = Record<string, unknown>;

function deepClone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

function deepMerge(under: Json, over: Json): Json {
  const out: Json = { ...under };
  for (const [key, value] of Object.entries(over)) {
    if (value === undefined) continue;
    const underValue = out[key];
    out[key] =
      value !== null && typeof value === 'object' && !Array.isArray(value) &&
      underValue !== null && typeof underValue === 'object' && !Array.isArray(underValue)
        ? deepMerge(underValue as Json, value as Json)
        : value;
  }
  return out;
}

function deepGet(section: Json, path: readonly string[]): unknown {
  let node: unknown = section;
  for (const key of path) {
    if (node === null || typeof node !== 'object') return undefined;
    node = (node as Json)[key];
  }
  return node;
}

function deepDelete(section: Json, path: readonly string[]): void {
  const parts = [...path];
  const last = parts.pop()!;
  let node: unknown = section;
  for (const key of parts) {
    if (node === null || typeof node !== 'object') return;
    node = (node as Json)[key];
  }
  if (node !== null && typeof node === 'object') delete (node as Json)[last];
}

class FakeSettings implements LogoutSettingsSeam, LoginProfileSettingsSeam {
  revision = new Map<string, number>();
  user = new Map<string, Json>();
  base = new Map<string, Json>();
  mutateCalls: { ns: string; ops: { op: string; path: readonly string[] }[] }[] = [];

  describe() {
    const namespaces = new Set<string>([...this.revision.keys(), ...this.user.keys(), ...this.base.keys()]);
    return [...namespaces].map((ns) => ({
      ns,
      value: deepMerge(deepClone(this.base.get(ns) ?? {}), this.user.get(ns) ?? {}),
      user: deepClone(this.user.get(ns) ?? {}),
      revision: this.revision.get(ns) ?? 0,
    }));
  }

  async update(): Promise<void> {
    throw new Error('本套件不涉及 update 路径');
  }

  async mutate(
    ns: string,
    ops: readonly { op: 'set' | 'unset'; path: readonly string[]; value?: unknown }[],
    expectedRevision?: number,
  ): Promise<void> {
    this.mutateCalls.push({ ns, ops: ops.map((op) => ({ op: op.op, path: op.path })) });
    if (expectedRevision !== undefined && (this.revision.get(ns) ?? 0) !== expectedRevision) throw CONFLICT;
    const section = this.user.get(ns) ?? {};
    for (const op of ops) {
      deepDelete(section, op.path);
    }
    this.user.set(ns, section);
    this.revision.set(ns, (this.revision.get(ns) ?? 0) + 1);
  }
}

/** 一套假体同时伺服登录行模型（describe 面）与登出执行（listRecords/delete/unset）。 */
class FakeCredentials implements LogoutCredentialsSeam, LoginCredentialsSeam {
  records = new Set<string>();
  refs = new Map<string, { configured: boolean; source: string }>();
  refAfterUnset: Record<string, { configured: boolean; source: string }> = {};
  deleteCalls: string[] = [];
  unsetCalls: string[] = [];
  setCalls: Array<{ ref: string; value: string }> = [];

  async listRecords(): Promise<readonly { key: string }[]> {
    return [...this.records.keys()].map((key) => ({ key }));
  }

  async describeRecord(key: string): Promise<{ configured: boolean }> {
    return { configured: this.records.has(key) };
  }

  async describe(ref: string): Promise<{ configured: boolean; source?: string; writable: boolean }> {
    const entry = this.refs.get(ref);
    if (entry === undefined) return { configured: false, writable: true };
    return { configured: entry.configured, source: entry.source, writable: true };
  }

  /** key 臂的写入面（真实桥在 harness 里可达——不再用旧假体挡门）。 */
  async set(ref: string, value: string): Promise<void> {
    this.setCalls.push({ ref, value });
    this.refs.set(ref, { configured: true, source: 'file' });
  }

  async deleteRecord(key: string): Promise<void> {
    this.deleteCalls.push(key);
    this.records.delete(key);
  }

  async unset(ref: string): Promise<void> {
    this.unsetCalls.push(ref);
    const backfill = this.refAfterUnset[ref];
    if (backfill !== undefined) this.refs.set(ref, { ...backfill });
    else this.refs.delete(ref);
  }
}

interface SurfaceOptions {
  /** settings `llm-pi-ai` user 层的 providers 段。 */
  providers?: Json;
  /** credentials store 里已配置的 record key 集合。 */
  records?: string[];
  zhipuRef?: { configured: boolean; source: string } | null;
  deepseekRef?: { configured: boolean; source: string } | null;
  deepseekRefAfterUnset?: { configured: boolean; source: string };
  /** `llm-deepseek` ns 在场（value.apiKeyEnv = DEEPSEEK_API_KEY）。 */
  officialNs?: boolean;
}

interface Harness {
  ctx: Context;
  state: RuntimeState;
  logger: Logger & { lines: string[] };
  pushed: PresentationEvent[];
  registry: Map<string, { name: string; handler: () => unknown }>;
  beginCalls: string[];
  credentials: FakeCredentials;
  settings: FakeSettings;
  bridge: CommandBridge;
}

function makeHarness(surface: SurfaceOptions = {}): Harness {
  const agent = {
    id: 'agent-1',
    status: 'idle',
    session: {
      id: 'session-1',
      header: { cwd: '/w', id: 'session-1' },
      seq: 1,
      snapshotEvents: () => [{ type: 'permission/preset' }],
      append: () => {},
    },
    followup: () => {},
    cancel: () => {},
    whenIdle: async () => {},
    dispose: async () => {},
  };
  const pushed: PresentationEvent[] = [];
  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => pushed.push(...batch),
    dispose: () => {},
  };
  const registry = new Map<string, { name: string; handler: () => unknown }>();
  const runtime: CommandRuntimeLike = {
    list: () => [...registry.values()] as never,
    register: (def) => {
      registry.set(def.name, def as never);
      return () => registry.delete(def.name);
    },
    async execute(_agent, line) {
      const def = registry.get(line.trim().split(' ')[0]!.slice(1));
      if (def === undefined) return undefined;
      const result = await def.handler();
      return { commandId: 'cmd', result } as never;
    },
  };
  const services = new Map<string, unknown>([['commands', runtime]]);
  const ctx = {
    get: (name: string): unknown => services.get(name),
    on: () => () => false,
  } as unknown as Context;

  const credentials = new FakeCredentials();
  for (const key of surface.records ?? []) credentials.records.add(key);
  if (surface.zhipuRef !== undefined && surface.zhipuRef !== null) credentials.refs.set(ZHIPU_REF, { ...surface.zhipuRef });
  if (surface.deepseekRef !== undefined && surface.deepseekRef !== null) {
    credentials.refs.set(DEEPSEEK_REF, { ...surface.deepseekRef });
  }
  if (surface.deepseekRefAfterUnset !== undefined) {
    credentials.refAfterUnset[DEEPSEEK_REF] = { ...surface.deepseekRefAfterUnset };
  }
  const settings = new FakeSettings();
  settings.revision.set('llm-pi-ai', 1);
  settings.user.set('llm-pi-ai', { providers: deepClone(surface.providers ?? {}) });
  settings.revision.set('dsh-build', 1);
  settings.user.set('dsh-build', { language: 'zh' });
  if (surface.officialNs === true) {
    settings.revision.set('llm-deepseek', 0);
    settings.user.set('llm-deepseek', { apiKeyEnv: DEEPSEEK_REF });
  }
  const logger = recordingLogger();
  services.set('credentials', credentials);
  services.set('settings', settings);

  const loginSurface: LoginSurfaceContext = {
    authorization: {
      list: () => [
        { key: 'llm-pi-ai/zhipu', label: 'zhipu', methods: [{ id: 'oauth', label: '浏览器登录' }], inFlight: false },
        {
          key: 'deepseek-account-platform/default',
          label: 'DeepSeek',
          methods: [{ id: 'browser', label: 'browser' }],
          inFlight: false,
        },
      ],
    },
    credentials,
    settings: settings as unknown as LoginSettingsSeam,
  };
  const beginCalls: string[] = [];
  const bridgeRef: { current: CommandBridge | null } = { current: null };
  const options: CommandBridgeOptions = {
    displayPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'display_picker', payload: {}, control: true }),
    statusPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'status_picker', payload: {}, control: true }),
    screenModeEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'screen_mode', payload: {}, control: true }),
    expandEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'expand', payload: {}, control: true }),
    rewindPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'rewind_picker', payload: {}, control: true }),
    modelPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'model_picker', payload: {}, control: true }),
    permissionPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'permission_picker', payload: {}, control: true }),
    loginBegin: (rowId: string) => {
      beginCalls.push(rowId);
      // 走**真实** LoginBridge 分支（key 臂可写引用），
      // 不再以「旧 unsupported 假体」的绿色冒充 12a 登录半边的证明；接线
      // 镜像 src/lifecycle.ts 的 loginBegin（现场构造 + revision 续起）。
      const row = loginRowFromRowId(rowId);
      if (row === null) return 'unsupported';
      const attempt = new LoginBridge(
        {
          pushControl: (event) => {
            bridgeRef.current?.advanceLoginRevision(event);
            pushed.push(event);
          },
          pushResult: (text, outcome) =>
            pushed.push({
              seq: RESYNC_CONTROL_SEQ,
              kind: 'command_result',
              payload: { text, ...(outcome === undefined ? {} : { outcome }) } as unknown as JsonValue,
              control: true,
            }),
          resolveRow: (id) => loginRowFromRowId(id) ?? undefined,
          authorization: {
            list: () => [],
            begin: async () => {
              throw new Error('probe: flow begin must not run in this suite');
            },
            cancel: () => {},
          },
          credentials,
          settings: settings as unknown as LoginSettingsSeam,
          logger,
          onSettled: () => () => {},
          onRecordUpdated: () => () => {},
        },
        bridgeRef.current?.loginRevision ?? 0,
      );
      return attempt.begin(row);
    },
    loginListingEvent: async () => {
      const rows = await buildLoginRows(loginSurface);
      if (rows === null) return buildLoginUnavailableEvent();
      return buildLoginListingEvent(rows, (bridgeRef.current?.loginRevision ?? 0) + 1, '');
    },
    logoutListingEvent: async () => {
      // 与 src/lifecycle.ts 的接线同构——目标状态读不可确认
      // （LogoutTargetsUnreadableError）降级为一行中性 command_result，而非
      // 向上抛（抛错走 runLogoutFromListing 的关闭 catch，是另一条腿）。
      let targets;
      try {
        targets = await buildLogoutTargets({ credentials, settings });
      } catch (error) {
        if (error instanceof LogoutTargetsUnreadableError) return buildLogoutUnreadableEvent();
        throw error;
      }
      return buildLogoutListingEvent(targets, (bridgeRef.current?.loginRevision ?? 0) + 1);
    },
    logoutRun: async (rowId: string) => {
      await runLogout(
        {
          credentials,
          settings,
          enabler: new LoginProfileEnabler({ settings, logger }),
          pushResult: (text, outcome) =>
            pushed.push({
              seq: RESYNC_CONTROL_SEQ,
              kind: 'command_result',
              payload: { text, ...(outcome === undefined ? {} : { outcome }) } as unknown as JsonValue,
              control: true,
            }),
          logger,
        },
        rowId,
      );
    },
  };
  const bridge = new CommandBridge((event) => pushed.push(event), () => {}, options);
  bridgeRef.current = bridge;
  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: null,
    session: agent.session,
    handle: { agent },
    native,
    batcher: null,
    disposeListener: null,
    disposeVisibilityWatch: null,
    toolPresenter: null,
    approvalAnswerer: null,
    disposeApproval: null,
    questionBridge: null,
    disposeQuestions: null,
    commandBridge: bridge,
    disposeCommands: null,
    disposeQueueWatch: null,
    configStore: null,
    displayEffective: null,
    statusEffective: null,
    languageEffective: null,
    startupModeEffective: null,
    sessionStartupEffective: null,
    jobOutputThrottleEffective: null,
    settingsScope: 'user',
    settingsRevision: 0,
    resumePickerRevision: 0,
    resumePickerFrameRevision: 0,
    resumePickerWatch: null,
    resumeSearch: null,
    lastScreenMode: null,
    thinkingCollapsed: true,
    recomputeConfigs: null,
    restartBusy: false,
    inputLockRequestId: null,
    tuiReady: true,
    modelSelectionRef: { current: { provider: 'p', model: 'm' }, assembled: undefined },
    modelCatalogRevision: 0,
    permissionCatalogRevision: 0,
    disposePermissionCatalogWatch: null,
    disposeAdaptersWatch: null,
    lastSeq: 0,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  bridge.install({ commands: runtime, on: () => () => false }, agent as never);
  return {
    ctx,
    state,
    logger,
    pushed,
    registry,
    beginCalls,
    credentials,
    settings,
    bridge,
  };
}

function recordingLogger(): Logger & { lines: string[] } {
  const lines: string[] = [];
  const push = (message: string) => lines.push(message);
  return { lines, info: push, warn: push, error: push, debug: push } as never;
}

const flush = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));

function submit(h: Harness, line: string): void {
  handleAction(h.ctx, { batchDelayMs: 1 } as unknown as PluginConfig, h.state, h.logger, {
    type: 'command-submit',
    line,
  } as TuiAction);
}

function commandResults(h: Harness): Array<{ text: string; outcome?: string }> {
  return h.pushed
    .filter((event) => event.kind === 'command_result')
    .map((event) => event.payload as { text: string; outcome?: string });
}

function listingPayload(h: Harness): {
  revision: number;
  phase: string;
  title?: string;
  list?: { rows: Array<{ id: string; kind: string; status?: string }>; emptyHint?: string };
} {
  const frames = h.pushed.filter((event) => event.kind === 'login_attempt');
  assert.equal(frames.length, 1, '恰好一帧 listing');
  return frames[0]!.payload as never;
}


test('12a 登出半边：引用有效无 record 的 provider 在登出列表成行，/logout <provider> 删那个引用', async () => {
  const h = makeHarness({
    providers: { zhipu: { apiKeyEnv: ZHIPU_REF } },
    zhipuRef: { configured: true, source: 'file' },
  });
  submit(h, '/logout');
  await flush();
  const payload = listingPayload(h);
  assert.equal(payload.title, t('logout.list.title'), '登出列表带自己的标题');
  const row = payload.list!.rows.find((entry) => entry.id === ZHIPU_ROW_ID);
  assert.ok(row !== undefined, '引用有效（无 record）的 provider 出现在登出列表');
  assert.equal(row!.kind, 'reference');
  submit(h, '/logout zhipu');
  await flush();
  assert.deepEqual(h.credentials.unsetCalls, [ZHIPU_REF], '删的是那个引用');
  assert.deepEqual(h.credentials.deleteCalls, [], '无 record 可删');
  const results = commandResults(h);
  assert.equal(results.length, 1, '只显示实际删除的结果');
  assert.equal(results[0]!.text, t('logout.ref.removed', { ref: ZHIPU_REF }));
  assert.equal(results[0]!.outcome, 'success');
  assert.equal(h.credentials.refs.has(ZHIPU_REF), false, '引用确实从 store 移除');
});

test('12a 登出半边：logout listing 的 Enter（login-select）经 mode 路由进登出执行器', async () => {
  const h = makeHarness({
    providers: { zhipu: { apiKeyEnv: ZHIPU_REF } },
    zhipuRef: { configured: true, source: 'file' },
  });
  submit(h, '/logout');
  await flush();
  handleAction(h.ctx, { batchDelayMs: 1 } as unknown as PluginConfig, h.state, h.logger, {
    type: 'login-select',
    revision: h.bridge.loginRevision,
    rowId: ZHIPU_ROW_ID,
  } as TuiAction);
  await flush();
  assert.deepEqual(h.credentials.unsetCalls, [ZHIPU_REF], 'Enter 走登出删除');
  assert.deepEqual(h.beginCalls, [], '不路由 loginBegin');
});

test('12a 对照：login listing 的 Enter 仍路由 loginBegin（mode 随打开的列表切回）', async () => {
  const h = makeHarness({
    providers: { zhipu: { apiKeyEnv: ZHIPU_REF } },
    zhipuRef: { configured: true, source: 'file' },
  });
  submit(h, '/login');
  await flush();
  const payload = listingPayload(h);
  // 登录列表里 zhipu 是 reference 行（profile 带 apiKeyEnv → flow 行过滤）。
  assert.ok(payload.list!.rows.some((row) => row.id === ZHIPU_ROW_ID && row.kind === 'reference'));
  handleAction(h.ctx, { batchDelayMs: 1 } as unknown as PluginConfig, h.state, h.logger, {
    type: 'login-select',
    revision: h.bridge.loginRevision,
    rowId: ZHIPU_ROW_ID,
  } as TuiAction);
  await flush();
  assert.deepEqual(h.beginCalls, [ZHIPU_ROW_ID], 'login 列表的行走 loginBegin');
  assert.deepEqual(h.credentials.unsetCalls, [], '不触发登出删除');
});

test('W12 F5：logout listing 的 Enter 删除成功后重推一帧新 listing（revision 递增、旧「已登录」行不再呈现）', async () => {
  const h = makeHarness({
    providers: { zhipu: { apiKeyEnv: ZHIPU_REF } },
    zhipuRef: { configured: true, source: 'file' },
  });
  submit(h, '/logout');
  await flush();
  const framesBefore = h.pushed.filter((event) => event.kind === 'login_attempt');
  assert.equal(framesBefore.length, 1);
  const first = framesBefore[0]!.payload as { revision: number; list?: { rows: Array<{ id: string; status?: string }> } };
  assert.equal(
    first.list!.rows.some((row) => row.id === ZHIPU_ROW_ID && row.status === 'configured'),
    true,
    '前置：旧行显示「已配置」（key 行不称已登录）',
  );
  handleAction(h.ctx, { batchDelayMs: 1 } as unknown as PluginConfig, h.state, h.logger, {
    type: 'login-select',
    revision: h.bridge.loginRevision,
    rowId: ZHIPU_ROW_ID,
  } as TuiAction);
  await flush();
  assert.deepEqual(h.credentials.unsetCalls, [ZHIPU_REF], '删除照常执行');
  const frames = h.pushed.filter((event) => event.kind === 'login_attempt');
  assert.equal(frames.length, 2, '删除后重推一帧新 listing（修复前列表滞留旧「已登录」行）');
  const refreshed = frames[1]!.payload as { revision: number; list?: { rows: Array<{ id: string; status?: string }> } };
  assert.ok(refreshed.revision > first.revision, '刷新帧 revision 递增');
  assert.equal(
    refreshed.list!.rows.some((row) => row.id === ZHIPU_ROW_ID),
    false,
    '旧的「已登录」行不再呈现',
  );
});

test('L9 N2 listingUnreadableRefresh：删除成功后刷新读取失败 → 递增 revision 的 closed 帧 + 事后措辞，旧「已登录」帧不滞留', async () => {
  const h = makeHarness({
    providers: { zhipu: { apiKeyEnv: ZHIPU_REF } },
    zhipuRef: { configured: true, source: 'file' },
  });
  submit(h, '/logout');
  await flush();
  const first = h.pushed.filter((event) => event.kind === 'login_attempt')[0]!.payload as {
    revision: number;
    phase: string;
    list?: { rows: Array<{ id: string; status?: string }> };
  };
  assert.equal(first.phase, 'listing', '前置：登出列表已打开（rev1）');
  // 删除成功那一刻起，刷新扫描的 listRecords 读失败（settings 保持可读——
  // 精确复刻 probe 的窗口：unset=1、刷新 scan 抛错）。
  const rawUnset = h.credentials.unset.bind(h.credentials);
  h.credentials.unset = async (ref: string) => {
    await rawUnset(ref);
    h.credentials.listRecords = async () => {
      throw new Error('synthetic record store unavailable');
    };
  };
  handleAction(h.ctx, { batchDelayMs: 1 } as unknown as PluginConfig, h.state, h.logger, {
    type: 'login-select',
    revision: h.bridge.loginRevision,
    rowId: ZHIPU_ROW_ID,
  } as TuiAction);
  await flush();
  assert.deepEqual(h.credentials.unsetCalls, [ZHIPU_REF], '删除本身成功执行');
  const frames = h.pushed.filter((event) => event.kind === 'login_attempt');
  assert.equal(frames.length, 2, '删除后恰好再推一帧 login_attempt（closed）——不得只推 command_result');
  const closed = frames[1]!.payload as { revision: number; phase: string };
  assert.equal(closed.phase, 'closed', '刷新读失败 → 浮层关闭（Rust 只认 login_attempt 的 closed 关层）');
  assert.ok(closed.revision > first.revision, 'closed 帧 revision 递增（Rust 丢弃 new_revision <= current 的整帧）');
  const results = commandResults(h);
  assert.equal(
    results.some((entry) => entry.text === t('logout.list.unreadable')),
    false,
    '首开列表的「未做任何更改」措辞不得复用到删除后的刷新',
  );
  assert.equal(results.at(-1)!.text, t('logout.list.refresh_unreadable'), '事后措辞：操作已执行、列表读不到、已关闭');
});

test('12a 登录半边：引用有效且可写时 /login 走真实桥 key 臂——中性提示、零题、零写', async () => {
  const h = makeHarness({
    providers: { zhipu: { apiKeyEnv: ZHIPU_REF } },
    zhipuRef: { configured: true, source: 'file' },
  });
  submit(h, '/login zhipu');
  await flush();
  assert.deepEqual(h.beginCalls, [ZHIPU_ROW_ID], '命中 reference 行进 loginBegin（真实桥，非旧 unsupported 假体）');
  const frames = h.pushed
    .filter((event) => event.kind === 'login_attempt')
    .map((event) => event.payload as { phase?: string });
  assert.equal(frames.length, 1, '恰好一帧结算（closed），不开尝试');
  assert.equal(frames[0]!.phase, 'closed');
  assert.equal(frames.some((frame) => frame.phase === 'prompting'), false, '零 secret 题：引用已配置不发题');
  const results = commandResults(h);
  assert.equal(results.length, 1);
  assert.equal(results[0]!.text, t('login.ref.exists', { ref: ZHIPU_REF }), '中性提示：引用已存在、可用 /logout 删除');
  assert.equal(results[0]!.outcome, undefined, '中性，不称成功');
  assert.deepEqual(h.credentials.setCalls, [], '零引用写');
  assert.deepEqual(h.credentials.unsetCalls, []);
  assert.deepEqual(h.credentials.deleteCalls, []);
  assert.equal(h.credentials.records.size, 0, '零 record 写：不写 record');
});

// 12b：/logout deepseek 的四行来源矩阵（官方行恒在列才可达 configured:false）

test('12b 矩阵 env 行：/logout deepseek 不写并如实回报来源', async () => {
  const h = makeHarness({ officialNs: true, deepseekRef: { configured: true, source: 'env' } });
  submit(h, '/logout deepseek');
  await flush();
  assert.deepEqual(h.credentials.unsetCalls, [], 'env 来源不调用 unset');
  const results = commandResults(h);
  assert.equal(results.length, 1);
  assert.equal(results[0]!.text, t('logout.ref.env', { source: 'env' }));
  assert.equal(results[0]!.outcome, undefined, '中性，不称成功');
});

test('12b 矩阵 file 行：unset 后重新解析为空 → 可称已登出', async () => {
  const h = makeHarness({ officialNs: true, deepseekRef: { configured: true, source: 'file' } });
  submit(h, '/logout deepseek');
  await flush();
  assert.deepEqual(h.credentials.unsetCalls, [DEEPSEEK_REF]);
  const results = commandResults(h);
  assert.equal(results[0]!.text, t('logout.ref.removed', { ref: DEEPSEEK_REF }));
  assert.equal(results[0]!.outcome, 'success');
});

test('12b 矩阵 .env 补位行：unset 后仍有值 → 报新来源标识且不称成功', async () => {
  const h = makeHarness({
    officialNs: true,
    deepseekRef: { configured: true, source: 'file' },
    deepseekRefAfterUnset: { configured: true, source: 'project-env' },
  });
  submit(h, '/logout deepseek');
  await flush();
  assert.deepEqual(h.credentials.unsetCalls, [DEEPSEEK_REF], '托管层确实 unset 过');
  const results = commandResults(h);
  assert.equal(results[0]!.text, t('logout.ref.backfill', { source: 'project-env' }), '报新来源标识');
  assert.equal(results[0]!.outcome, undefined, '不得声称成功');
  assert.notEqual(results[0]!.text, t('logout.ref.removed', { ref: DEEPSEEK_REF }), '不是「已登出」');
});

test('12b 矩阵 configured:false 行：官方行未配置也在列，无操作并给中性提示', async () => {
  const h = makeHarness({ officialNs: true, deepseekRef: { configured: false, source: 'file' } });
  submit(h, '/logout');
  await flush();
  const payload = listingPayload(h);
  const official = payload.list!.rows.find((row) => row.id === OFFICIAL_ROW_ID);
  assert.ok(official !== undefined, '官方引用行恒在列');
  assert.equal(official!.status, 'not-configured');
  submit(h, '/logout deepseek');
  await flush();
  assert.deepEqual(h.credentials.unsetCalls, [], 'configured:false 无操作');
  assert.deepEqual(h.credentials.deleteCalls, []);
  const results = commandResults(h);
  assert.equal(results.length, 1, '只显示无可删除凭据的结果');
  assert.equal(results[0]!.text, t('logout.ref.not_configured'), '「当前没有该凭据」');
  assert.equal(results[0]!.outcome, undefined);
});


test('/logout deepseek 命中多目标（pi-ai record 行 + 官方行）→ 先列表让用户选，绝不猜', async () => {
  const h = makeHarness({
    providers: { deepseek: {} },
    records: ['llm-pi-ai/deepseek'],
    officialNs: true,
    deepseekRef: { configured: true, source: 'file' },
  });
  submit(h, '/logout deepseek');
  await flush();
  assert.deepEqual(h.credentials.deleteCalls, [], '多目标不猜：零删除');
  assert.deepEqual(h.credentials.unsetCalls, []);
  const payload = listingPayload(h);
  const ids = payload.list!.rows.map((row) => row.id);
  assert.ok(ids.includes('deepseek:llm-pi-ai:deepseek:'), 'pi-ai deepseek record 行在列');
  assert.ok(ids.includes(OFFICIAL_ROW_ID), '官方行在列');
  const results = commandResults(h);
  assert.equal(results.length, 0, '打开选择列表本身就是反馈');
});

test('/logout <未知>（执行器已接线）：恰好一行 error、零操作、绝不回显参数', async () => {
  const secret = 'sk-fixture-0';
  const h = makeHarness({ officialNs: true, deepseekRef: { configured: true, source: 'file' } });
  submit(h, `/logout ${secret}`);
  await flush();
  assert.equal(h.pushed.filter((event) => event.kind === 'login_attempt').length, 0, '不开列表');
  const results = commandResults(h);
  assert.equal(results.length, 1);
  assert.equal(results[0]!.outcome, 'error');
  assert.equal(results[0]!.text, t('login.unknown'));
  assert.ok(!JSON.stringify(h.pushed).includes(secret), '任何事件不出现参数');
  assert.ok(!h.logger.lines.join('\n').includes(secret), '日志不出现参数');
  assert.deepEqual(h.credentials.unsetCalls, []);
  assert.deepEqual(h.credentials.deleteCalls, []);
});

test('零行：登出列表给中性 emptyHint 与标题', async () => {
  const h = makeHarness();
  submit(h, '/logout');
  await flush();
  const payload = listingPayload(h);
  assert.equal(payload.list!.rows.length, 0, '无 record、无引用行、无官方 ns → 零行');
  assert.equal(payload.list!.emptyHint, t('logout.list.empty'));
  assert.equal(payload.title, t('logout.list.title'));
});
