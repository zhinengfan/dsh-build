/**
 * （七）+ 负向契约 acceptance:
 * `/settings` 浮层的载荷/动作形状、三层写入，以及 `/display` 不再承载
 * language / startupMode / sessionStartup。
 *
 * 覆盖：
 * - `settings_picker`：有序字段表（Bool + Enum）、label 本地化、scope、revision、
 *   notice（可选）；
 * - `settings-apply`：按 scope 写 session（内存）/ project（workspace 文件）/
 *   user（ctx.settings namespace），成功后重推面板（revision 自增）+ 可见反馈；
 * - 保存比较目标字段的显式基线，面板刷新独立于来源收据；
 * - 未知字段 / 非法取值 → 忽略而不崩溃；
 * - 负向：`display_picker` 载荷无这三行，`display-apply` 只写显示层
 *   （不触碰 language/startupMode/sessionStartup）；
 * - `/settings` 与 `/config`、`/preferences`、`/prefs` 各自注册、共享 handler。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import type { Context, Logger } from '@deepseek-ai/cordis';
import { SettingsConflictError, type SettingsNamespace, type SettingsPathOp } from '@deepseek-ai/dsh-settings';
import z from '@deepseek-ai/schemastery';
import { saveProfileSettings } from '../src/actions/config.js';
import { describeProfile, settingsFailure, type ProfileForm } from '../src/config/profile-settings.js';

import { buildSettingsPickerPayload, ConfigStore } from '../src/config/scopes.js';
import { UserSettingsLayer } from '../src/config/user-settings.js';
import { resolveDisplayEffective } from '../src/config/display-catalog.js';
import { resolveStatusEffective } from "../src/config/status-catalog.js";
import { commitSettings, type SettingsSettlement } from '../src/config/settings-commit.js';
import { deliveryToken } from '../src/runtime/session-transition.js';
import { loadWorkspaceSettings, readWorkspaceSection, updateWorkspaceSection, workspaceSettingsPath } from '../src/config/workspace.js';
import { buildSettingsPickerControlEvent, buildStatusPickerControlEvent } from '../src/pickers.js';
import { buildDisplayPickerControlEvent, handleAction } from '../src/index.js';
import type { RuntimeState } from '../src/index.js';
import { CommandBridge } from '../src/commands.js';
import type { CommandRuntimeLike } from '../src/commands.js';
import { setUiLocale, uiLocale, type UiLocale } from '../src/i18n.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { ConfigSaveField, NativeBinding, PluginConfig, PresentationEvent, TuiAction } from '../src/types.js';
import { currentLiveEntryOf } from '../src/runtime/state.js';
import { adoptLegacyWindow, bindTestWindow, windowOf } from './helpers/window.js';

setUiLocale('zh');

function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

const config = { batchDelayMs: 1 } as unknown as PluginConfig;

function publicSettings() {
  const form: ProfileForm<{ color: string }> = { ns: 'sample', fields: { color: value => typeof value === 'string' } };
  const row = {
    ns: form.ns, revision: 7, base: { color: 'green' }, user: { color: 'blue', other: 'keep' },
    value: { color: 'blue' }, secrets: [{ path: ['private'], set: true }],
    schema: z.object({ color: z.string(), other: z.string(), private: z.string().role('secret') }).toJSON() as unknown,
  };
  const calls: { ns: string; ops: readonly SettingsPathOp[]; revision: number }[] = [];
  const service = {
    writable: true,
    rows: [row],
    reads: 0,
    describe(options: unknown) {
      assert.deepEqual(options, { redactSecrets: true });
      this.reads++;
      return this.rows;
    },
    async mutate(ns: string, ops: readonly SettingsPathOp[], revision: number) {
      calls.push({ ns, ops, revision });
      await this.write();
    },
    async write() { row.user.color = 'red'; row.revision++; },
  };
  const services: Record<string, unknown> = { settings: service, profileContext: { name: 'demo' } };
  const ctx = { get: (name: string) => services[name] } as unknown as Context;
  const read = () => describeProfile(ctx).entry(form);
  const base = read();
  const save = (color: string | null = 'red') => saveProfileSettings(ctx, form, base, { color });
  return { form, row, calls, service, services, ctx, read, base, save };
}

test('profile errors hide secrets before shortening and strip terminal and direction controls', () => {
  const failure = settingsFailure(new Error('x'.repeat(205) + ' Authorization: Bearer <sample>'));
  assert.doesNotMatch(failure.reason, /xxx|sample/);
  for (const label of ['Authorization: Digest <sample>', 'api_key: <sample>', 'cookie: <sample>']) {
    const multiline = settingsFailure(new Error('unlabelled private fragment\r\n' + label));
    assert.equal(multiline.reason, failure.reason);
  }
  const display = settingsFailure(new Error('\x1b[31mDenied\x1b[0m\u202e\u0085oops\nignored'));
  assert.equal(display.reason, 'Denied  oops');
  assert.equal(settingsFailure('a'.repeat(501)).reason.length, 200);
});

test('redacted profile edits exclude secrets, unrelated fields, missing entries and missing services', async () => {
  const h = publicSettings();
  assert.deepEqual(h.base.user, { color: 'blue' });
  assert.equal(h.base.profile, 'demo');
  assert.equal(describeProfile(h.ctx).entry({ ns: 'sample', fields: { private: () => true } }).access, 'missing');
  await saveProfileSettings(h.ctx, h.form, h.base, { color: 'red', other: 'bad' } as { color: string });
  h.row.secrets.push({ path: ['color', 'nested'], set: true });
  assert.equal((await h.save()).status, 'missing');
  h.service.writable = false;
  h.service.rows = [];
  assert.equal((await h.save(null)).status, 'missing');
  delete h.services.settings;
  assert.equal((await h.save()).status, 'missing');
  assert.deepEqual(h.calls, []);
});

test('redacted forms never expose or replace a union with a dormant secret field', async () => {
  const h = publicSettings();
  h.row.schema = z.object({
    color: z.union([z.string(), z.object({ token: z.string().role('secret') })]),
  }).toJSON();
  assert.equal(h.read().access, 'missing');
  assert.deepEqual(h.read().user, {});
  assert.equal((await h.save()).status, 'missing');
  assert.deepEqual(h.calls, []);
});

test('pending profile writes are read back and cannot be repeated through a reopened form', async test => {
  test.mock.timers.enable({ apis: ['setTimeout'] });
  const h = publicSettings();
  let release!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  h.service.write = async () => {
    await gate;
    h.row.user.color = h.row.value.color = 'red';
  };
  let pending: string | undefined;
  const write = saveProfileSettings(h.ctx, h.form, h.base, { color: 'red' }, {
    onPending: result => {
      pending = result.status;
      assert.equal(result.current.user.color, 'blue');
      assert.equal(result.saved, false);
    },
  });
  test.mock.timers.tick(5000);
  assert.equal(pending, 'unknown');
  h.services.settings = new Proxy(h.service, {});
  assert.equal((await saveProfileSettings(h.ctx, h.form, h.read(), { color: 'red' })).status, 'unknown');
  assert.equal(h.calls.length, 1);
  release();
  assert.equal((await write).status, 'saved');
  assert.equal(h.calls.length, 1);
});

test('a result in a different profile cannot verify the original write', async () => {
  const h = publicSettings();
  h.service.write = async () => {
    h.services.profileContext = { name: 'switched' };
    h.row.user.color = h.row.value.color = 'red';
  };
  const result = await h.save();
  assert.equal(result.status, 'unknown');
  assert.equal(result.saved, false);
  assert.equal(result.effective, false);
  assert.equal(result.current.profile, 'switched');
});

test('read-only profile and explicit refusal keep the profile, field and reason for both save and unset', async () => {
  const h = publicSettings();
  h.service.writable = false;
  for (const value of ['red', null]) assert.equal((await h.save(value)).status, 'denied');
  assert.deepEqual(h.calls, []);
  h.service.writable = true;
  h.service.write = async () => { throw Object.assign(new Error('local policy'), { code: 'EACCES' }); };
  const result = await h.save(null);
  assert.equal(result.status, 'denied');
  assert.deepEqual(result.fields, ['color']);
  assert.match(result.reason!, /EACCES.*local policy/);
  assert.deepEqual(h.calls, [{ ns: 'sample', ops: [{ op: 'unset', path: ['color'] }], revision: 7 }]);
  assert.equal(result.current.user.color, 'blue');
});

test('SettingsConflictError returns actual values without resending at the fresh revision', async () => {
  const h = publicSettings();
  h.service.write = async () => {
    h.row.user.color = h.row.value.color = 'yellow';
    h.row.revision++;
    throw new SettingsConflictError('sample' as SettingsNamespace, 7, 8);
  };
  const conflict = await h.save();
  assert.equal(conflict.status, 'conflict');
  assert.deepEqual(conflict.current.user, { color: 'yellow' });
  assert.equal(conflict.current.revision, 8);
  assert.equal((await h.save()).status, 'conflict');
  assert.deepEqual(h.calls.map(item => item.revision), [7]);
});

test('a lost write receipt triggers readback and no retry, even when the write actually landed', async () => {
  const h = publicSettings();
  h.service.write = async () => {
    h.row.user.color = h.row.value.color = 'red';
    throw new Error('lost response');
  };
  const result = await h.save();
  assert.equal(result.status, 'unknown');
  assert.equal(result.reason, 'lost response');
  assert.equal(result.saved, true);
  assert.equal(result.effective, true);
  assert.equal(h.service.reads, 3);
  assert.equal(h.calls.length, 1);
});

test('profile verification distinguishes the persisted override, live value and failed readback', async () => {
  const h = publicSettings();
  const saved = await h.save();
  assert.equal(saved.status, 'saved');
  assert.equal(saved.effective, false);
  assert.equal(saved.current.value.color, 'blue');
  assert.deepEqual(h.calls, [{ ns: 'sample', ops: [{ op: 'set', path: ['color'], value: 'red' }], revision: 7 }]);
  const same = publicSettings();
  same.service.write = async () => { same.row.value.color = 'red'; };
  const liveOnly = await same.save();
  assert.equal(liveOnly.status, 'unknown');
  assert.equal(liveOnly.saved, false);
  assert.equal(liveOnly.effective, true);
  const unreadable = publicSettings();
  unreadable.service.write = async () => { unreadable.service.describe = () => { throw new Error('failed read'); }; };
  const unknown = await unreadable.save();
  assert.equal(unknown.status, 'unknown');
  assert.equal(unknown.reason, 'failed read');
  assert.equal(unreadable.calls.length, 1);
});

test('settings_picker 载荷：有序字段表 + Bool/Enum 形状 + scope/revision/notice', () => {
  const payload = buildSettingsPickerPayload({
    values: { language: 'zh', startupMode: 'minimal', sessionStartup: 'new', jobOutputThrottle: '1s' },
    scope: 'session',
    revision: 7,
    notice: '已保存',
  });
  assert.deepEqual(payload.fields.map((f) => f.id), [
    'language',
    'theme',
    'startupMode',
    'sessionStartup',
    'jobOutputThrottle',
  ]);
  const language = payload.fields[0]!;
  const theme = payload.fields.find(field => field.id === "theme");
  assert.equal(theme?.value, "catppuccin");
  assert.ok(theme?.options?.some(option => option.id === "terminal"));
  assert.equal(language.kind, 'enum');
  assert.equal(language.value, 'zh');
  assert.deepEqual(language.options?.map((o) => o.id), ['system', 'zh', 'en']);
  assert.ok(language.label.length > 0 && language.options!.every((o) => o.label.length > 0), 'label 已在 TS 侧本地化');
  assert.deepEqual(payload.fields.map(({ label }) => label), [
    '界面语言', '界面主题', '启动界面', '会话启动方式', '后台输出提示',
  ]);
  assert.equal(language.labels?.en, 'Interface language');
  assert.ok(language.options?.every(({ labels }) => Boolean(labels?.zh && labels.en)));
  assert.equal(payload.scope, 'session');
  assert.deepEqual(payload.scopes, ['session', 'project', 'user']);
  assert.equal(payload.revision, 7);
  assert.equal(payload.notice, '已保存');
  const bare = buildSettingsPickerPayload({
    values: { language: 'system', startupMode: 'fullscreen', sessionStartup: 'claim', jobOutputThrottle: '1s' },
    scope: 'user',
    revision: 1,
  });
  assert.equal('notice' in bare, false, '没有 notice 时载荷不含该键');
});


interface Harness {
  ctx: Context;
  state: RuntimeState;
  logger: Logger;
  pushed: PresentationEvent[];
  updates: Array<Record<string, unknown>>;
  dir: string;
  store: ConfigStore;
  /** the hot-committed user-layer readback model (config volatile seam). */
  liveModel: Record<string, unknown>;
  dispose(): void;
}

function makeHarness(
  opts: { dropUserWrites?: boolean; failUserWrites?: boolean; store?: ConfigStore } = {},
): Harness {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-build-settings-'));
  const pushed: PresentationEvent[] = [];
  const updates: Array<Record<string, unknown>> = [];
  // user 层 hot-commit 的 live 模型（scope.update 合并；生产由 volatile
  // ref 承载，读回经 liveSettingsOf）。 （①）：get 回读 live
  // 模型（被写 scope 层的回读比对面）；dropUserWrites 模拟宿主全 schema
  // 重解析丢弃（调用发生、引用不变）。
  const liveModel: Record<string, unknown> = {};
  const native: NativeBinding = {
    startTui: () => {},
    pushEvents: (batch) => pushed.push(...batch),
    dispose: () => {},
  };
  const scope = {
    get: () => ({ ...liveModel }),
    update: async (patch: object) => {
      updates.push(patch as Record<string, unknown>);
      if (opts.failUserWrites === true) throw new Error('host rejected the write');
      if (opts.dropUserWrites === true) return;
      // hot-commit 模型 —— user 层补写即 live（生产由 volatile ref 承载）。
      Object.assign(liveModel, patch);
    },
    readUserSection: () => ({ ...liveModel }),
    watch: () => () => {},
  };
  const store = opts.store ?? new ConfigStore(scope, () => dir);
  const ctx = { get: () => undefined, on: () => () => false } as unknown as Context;
  const state = {
    disposed: false,
    inputStopped: false,
    resyncRequested: false,
    sessions: { flush: async () => {}, get: () => undefined, list: () => [] },
    session: { id: 'session-1', header: { cwd: dir }, seq: 0, snapshotEvents: () => [], append: () => {} },
    handle: null,
    native,
    batcher: null,
    disposeListener: null,
    disposeVisibilityWatch: null,
    toolPresenter: null,
    approvalAnswerer: null,
    disposeApproval: null,
    questionBridge: null,
    disposeQuestions: null,
    commandBridge: null,
    disposeCommands: null,
    disposeQueueWatch: null,
    configStore: store,
    displayEffective: null,
    statusEffective: null,
    languageEffective: 'en',
    startupModeEffective: 'fullscreen',
    sessionStartupEffective: 'claim',
    jobOutputThrottleEffective: null,
    settingsScope: 'user',
    settingsRevision: 3,
    lastScreenMode: null,
    thinkingDefault: 'auto',
    // 热提交读回模型 —— 生产 recomputeSettings 从 volatile ref + store
    // 层折 effective；测试桩按同源折（session 内存层 > project 文件 >
    // user liveModel），供 settings-apply 的「无效值被忽略」回读比对。
    recomputeConfigs: () => {
      const ws = loadWorkspaceSettings(dir);
      state.languageEffective =
        store.languageSession().language ??
        ws?.language ??
        store.languageUser().language ??
        state.languageEffective;
      state.startupModeEffective =
        ws?.startupMode ??
        (liveModel.startupMode as typeof state.startupModeEffective) ??
        state.startupModeEffective;
      state.sessionStartupEffective =
        ws?.sessionStartup ??
        (liveModel.sessionStartup as typeof state.sessionStartupEffective) ??
        state.sessionStartupEffective;
    },
    restartBusy: false,
    inputLockRequestId: null,
    tuiReady: true,
    modelSelectionRef: { current: undefined, assembled: undefined },
    modelCatalogRevision: 0,
    permissionCatalogRevision: 0,
    disposePermissionCatalogWatch: null,
    disposeAdaptersWatch: null,
    lastSeq: 0,
    snapshotBuilder: null,
    disposeSnapshotTimer: null,
    workSurfaces: null,
    fileReferenceQuery: null,
    transitionCoordinator: new AgentTransitionCoordinator(),
  } as unknown as RuntimeState;
  adoptLegacyWindow(state);
  return {
    ctx,
    state,
    logger: loggerStub(),
    pushed,
    updates,
    dir,
    store,
    liveModel,
    dispose: () => rmSync(dir, { recursive: true, force: true }),
  };
}

function settlementOf(event: PresentationEvent) {
  const result = event.payload;
  if (event.kind !== 'config_save_result' || !result || typeof result !== 'object' || Array.isArray(result)) return undefined;
  return result;
}

let requestId = 0;
const apply = async (
  harness: Harness,
  values: Record<string, string | boolean>,
  options: { scope?: 'session' | 'project' | 'user' } = {},
): Promise<void> => {
  const scope = options.scope ?? 'user';
  let baseline;
  try {
    const store = currentLiveEntryOf(harness.state)?.configStore;
    baseline = scope === 'user' ? store?.readSavedUserSettings().raw
      : scope === 'project' ? store?.readProjectSection() : store?.explicitSessionScalars();
  } catch {
    baseline = undefined;
  }
  const id = String(++requestId);
  handleAction(harness.ctx, config, harness.state, harness.logger, {
    type: 'config-save',
    sessionId: harness.state.activeSessionId!,
    generation: harness.state.transitionCoordinator.generation,
    requestId: id,
    scope: 'settings',
    values: { [scope]: { fields: Object.fromEntries(Object.entries(values).map(([field, desired]) => {
      const explicit = baseline && Object.entries(baseline).find(([key]) => key === field)?.[1];
      const base = typeof explicit === 'string' || typeof explicit === 'boolean' ? explicit : null;
      return [field, { desired, base }];
    })) } },
  });
  for (let turn = 0; turn < 100 && !harness.pushed.some(event => settlementOf(event)?.requestId === id); turn += 1) {
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
  assert.ok(harness.pushed.some(event => settlementOf(event)?.requestId === id), 'settled save');
};

test('a repeated request writes once and a stale source gets its own failure receipt', async () => {
  const h = makeHarness();
  try {
    const request: Extract<TuiAction, { type: 'config-save' }> = {
      type: 'config-save', scope: 'settings', sessionId: 'session-1', generation: 0, requestId: '1',
      values: { user: { fields: { theme: { base: null, desired: 'nord' } } } },
    };
    handleAction(h.ctx, config, h.state, h.logger, request);
    handleAction(h.ctx, config, h.state, h.logger, request);
    assert.equal((await waitForSettingsSave(h, '1')).outcome, 'success');
    handleAction(h.ctx, config, h.state, h.logger, { ...request, requestId: '2', sessionId: 'other' });
    const receipts = h.pushed.map(settlementOf).filter(value => value !== undefined);
    assert.deepEqual(receipts.map(({ requestId, sessionId, outcome }) => [requestId, sessionId, outcome]),
      [['1', 'session-1', 'success'], ['2', 'other', 'error']]);
    assert.deepEqual(h.updates, [{ theme: 'nord' }]);
  } finally {
    h.dispose();
  }
});

test('settings-apply：project scope 写 workspace 文件（Bool 与三个枚举都能落地）', async () => {
  const harness = makeHarness();
  try {
    await apply(harness, { language: 'zh' }, { scope: 'project' });
    await apply(harness, { startupMode: 'minimal' }, { scope: 'project' });
    await apply(harness, { sessionStartup: 'new' }, { scope: 'project' });
    const text = readFileSync(join(harness.dir, '.dsh-build', 'settings.yaml'), 'utf8');
    assert.match(text, /language: zh/);
    assert.match(text, /startupMode: minimal/);
    assert.match(text, /sessionStartup: new/);
    // 每次成功都重推面板（revision 自增）+ 一条可见反馈。
    const pickers = harness.pushed.filter((event) => event.kind === 'settings_picker');
    assert.equal(pickers.length, 3);
    const revisions = pickers.map((event) => (event.payload as { revision: number }).revision);
    assert.deepEqual(revisions, [4, 5, 6]);
    assert.equal(harness.pushed.filter(event => settlementOf(event)?.outcome === 'success').length, 3);
    assert.equal(harness.pushed.filter((event) => event.kind === 'command_result').length, 0);
    assert.equal(harness.state.settingsRevision, 6);
  } finally {
    harness.dispose();
  }
});

test('settings-apply：user scope 写 user 层（0.1.7-rc.2 经 ctx.settings.update 表单缝）；session scope 只写内存', async () => {
  const harness = makeHarness();
  try {
    await apply(harness, { language: 'zh' }, { scope: 'user' });
    assert.deepEqual(harness.updates, [{ language: 'zh' }]);
    await apply(harness, { sessionStartup: 'new' }, { scope: 'user' });
    assert.deepEqual(harness.updates[1], { sessionStartup: 'new' });

    await apply(harness, { startupMode: 'remember' }, { scope: 'session' });
    assert.equal(harness.state.startupModeEffective, 'fullscreen');
    await apply(harness, { language: 'en' }, { scope: 'session' });
    assert.deepEqual(harness.store.languageSession(), { language: 'en' });
    assert.deepEqual(harness.updates.length, 2, 'session scope 不写 user 层');
  } finally {
    harness.dispose();
  }
});

test('reopening settings between a theme settlement and the next save preserves the queued edit', async () => {
  const harness = makeHarness();
  try {
    await apply(harness, { theme: 'default-dark' }, { scope: 'project' });
    buildSettingsPickerControlEvent(harness.state);
    await apply(harness, { theme: 'gruvbox' }, { scope: 'project' });

    assert.equal(readWorkspaceSection(workspaceSettingsPath(harness.dir)).theme, 'gruvbox');
    assert.equal(harness.pushed.map(settlementOf).filter(Boolean).at(-1)?.outcome, 'success');
  } finally {
    harness.dispose();
  }
});

test('settings-apply：未知字段中性 noop；本地 normalize 拒收归「值不受支持」（不归宿主）', async () => {
  const harness = makeHarness();
  try {
    await apply(harness, { notAField: 'x' });
    // （双归因）：`klingon` 在插件本地 normalize 白名单即被
    // 拒收（根本不落盘、不达宿主）→ 归「值不受支持」，不是「宿主校验拦截」。
    await apply(harness, { language: 'klingon' });
    assert.deepEqual(harness.updates, [], '本地拒收与未知字段都不落盘');
    const pickers = harness.pushed.filter((event) => event.kind === 'config_save_result');
    assert.equal(pickers.length, 2);
    for (const picker of pickers) {
      const message = String(settlementOf(picker)?.text ?? '');
      assert.match(message, /值不受支持|unsupported value/);
      assert.doesNotMatch(message, /宿主校验拦截|host validation/);
    }
    assert.equal(harness.state.disposed, false);
  } finally {
    harness.dispose();
  }
});


test('settings-apply（M4-①）：project 层遮蔽下写 user 层 → 持久成功，不再误报「无效值被忽略」', async () => {
  const harness = makeHarness();
  try {
    // project 层先写 zh：effective 被高层遮蔽。
    await apply(harness, { language: 'zh' }, { scope: 'project' });
    // 向 user 层写 en：写入成功且持久（hot-commit），effective 仍是 zh ——
    // 旧实现按 effective 比对会把这条合法写入误报成「无效值被忽略」。
    await apply(harness, { language: 'en' }, { scope: 'user' });
    assert.equal(harness.state.languageEffective, 'en');
    assert.equal(loadWorkspaceSettings(harness.dir)?.language, 'zh');
    assert.equal(harness.store.languageSession().language, 'en');
    assert.deepEqual(harness.updates.at(-1), { language: 'en' }, 'user 层写入已落盘');
    const result = harness.pushed.filter((event) => event.kind === 'config_save_result').at(-1)!;
    const text = String(settlementOf(result)?.text ?? '');
    assert.doesNotMatch(text, /无效值被忽略|Invalid value ignored/, '高层遮蔽不再误报');
    assert.match(text, /已保存|Saved/, '持久成功照常反馈');
  } finally {
    harness.dispose();
  }
});

test('settings-apply（M4-①）：宿主 hot-commit 丢弃 → 被写层回读显形为「无效值被忽略」', async () => {
  // dropUserWrites：update 调用发生但 live 引用不变（宿主全 schema 重解析
  // 丢弃的等形）—— 被写 scope 层回读即差集显形。
  const harness = makeHarness({ dropUserWrites: true });
  try {
    await apply(harness, { language: 'zh' }, { scope: 'user' });
    assert.equal(harness.updates.length, 1, '写入调用发生（到达宿主）');
    const picker = harness.pushed.filter((event) => event.kind === 'config_save_result').at(-1)!;
    assert.match(String(settlementOf(picker)?.text ?? ''), /保存结果待确认|save is unconfirmed/);
  } finally {
    harness.dispose();
  }
});


test('settings-apply（M4-②）：update 传 expectedRevision，宿主守卫拒 → 「修订冲突」', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-build-settings-conflict-'));
  try {
    let hostRevision = 7;
    let concurrentWriteArmed = false;
    const updates: Array<{ patch: object; expectedRevision?: number }> = [];
    // hot-commit 的 live 值（宿主成功写入后 volatile ref 可见 —— readBack
    // 的被写层回读面）。
    const live: Record<string, unknown> = {};
    // 宿主 SettingsForms 的守卫形状（装机 dsh-settings lib/index.js:511）：
    // 仅当 expectedRevision !== 当前 revision 才抛 SettingsConflictError。
    const settingsCtx = {
      settings: {
        describe: () => [{ ns: 'dsh-build', revision: hostRevision, user: { ...live } }],
        update: async (_ns: string, patch: object, expectedRevision?: number) => {
          updates.push({ patch, expectedRevision });
          // 并行修改落在 describe 之后、守卫比对之前（真实的交错窗口）。
          if (concurrentWriteArmed) {
            hostRevision += 1;
            live.language = 'system';
            concurrentWriteArmed = false;
          }
          if (expectedRevision !== hostRevision) {
            throw Object.assign(new Error('refused: concurrent write'), {
              code: 'SETTINGS_CONFLICT',
              expected: expectedRevision,
              actual: hostRevision,
            });
          }
          Object.assign(live, patch);
          hostRevision += 1;
        },
        configure: () => () => {},
      },
    } as unknown as Context;
    const store = new ConfigStore(
      new UserSettingsLayer(settingsCtx, {
        language: { get: () => live.language },
      } as unknown as PluginConfig),
      () => dir,
    );
    const harness = makeHarness({ store });
    try {
      // 第一次写：expectedRevision 来自 describe（生产可达的证据）。
      await apply(harness, { language: 'zh' }, { scope: 'user' });
      assert.equal(updates[0]?.expectedRevision, 7, 'update 携带 describe 的 revision（M4-② 接通）');
      const saved = harness.pushed.filter((event) => event.kind === 'config_save_result').at(-1)!;
      assert.match(String(settlementOf(saved)?.text), /已保存|Saved/);

      // 第二次写前，并行客户端推进 revision → 宿主守卫拒绝。
      const previousPanelRevision = harness.state.settingsRevision;
      const beforeConflict = harness.pushed.length;
      concurrentWriteArmed = true;
      await apply(harness, { language: 'en' }, { scope: 'user' });
      const conflictEvents = harness.pushed.slice(beforeConflict);
      const pickers = conflictEvents.filter((event) => event.kind === 'settings_picker');
      assert.equal(pickers.length, 1);
      const payload = pickers[0]?.payload as {
        revision: number;
        scope: string;
        fields: { id: string; value: unknown; scopeValues?: { user?: { value: unknown } } }[];
      };
      assert.match(
        String(conflictEvents.map(settlementOf).find(Boolean)?.text ?? ''),
        /已在别处更改|settings changed elsewhere/,
        'SETTINGS_CONFLICT → 「修订冲突」措辞（生产可达路径，非手工构造错误）',
      );
      assert.equal(payload.revision, previousPanelRevision + 1);
      assert.equal(payload.scope, 'user');
      const language = payload.fields.find(({ id }) => id === 'language');
      assert.equal(language?.value, 'zh');
      assert.equal(language?.scopeValues?.user?.value, 'system');
      assert.deepEqual(store.languageSession(), {});
      assert.equal(conflictEvents.some(({ kind }) => kind === 'command_result'), false);
      assert.deepEqual(
        updates.map((u) => u.expectedRevision),
        [7, 8],
        '第二次写携带 describe 的 8，被宿主守卫拒绝（revision 已被并行推进）',
      );
      assert.equal(harness.state.disposed, false);
    } finally {
      harness.dispose();
    }
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('settings-apply 记住写入的 scope：重推的面板停在同一层（R1-05 回归）', async () => {
  const harness = makeHarness();
  try {
    assert.equal(harness.state.settingsScope, 'user', '起始 scope');
    await apply(harness, { startupMode: 'minimal' }, { scope: 'project' });
    assert.equal(harness.state.settingsScope, 'project', '写 project 后状态记住 project');
    const picker = harness.pushed.filter((event) => event.kind === 'settings_picker').at(-1)!;
    assert.equal(
      (picker.payload as { scope: string }).scope,
      'project',
      '重推载荷带着同一个 scope，面板选择器不弹回宿主默认',
    );
    await apply(harness, { language: 'en' }, { scope: 'session' });
    const sessionPicker = harness.pushed.filter((event) => event.kind === 'settings_picker').at(-1)!;
    assert.equal((sessionPicker.payload as { scope: string }).scope, 'session');
  } finally {
    harness.dispose();
  }
});

test('a startup save confirms its persisted value without a launch notice', async () => {
  const harness = makeHarness();
  try {
    await apply(harness, { startupMode: 'minimal' }, { scope: 'project' });
    const picker = harness.pushed.filter(event => event.kind === 'config_save_result').at(-1)!;
    const result = settlementOf(picker);
    assert.deepEqual(result?.saved, { project: { startupMode: 'minimal' } });
    assert.equal(result?.outcome, 'success');
    assert.doesNotMatch(String(result?.text ?? ''), /下次启动生效|Takes effect next time/);
    assert.equal(harness.pushed.filter(event => event.kind === 'command_result').length, 0);
  } finally {
    harness.dispose();
  }
});

test('one request saves the same field to user, project and conversation in scope order', async () => {
  const h = makeHarness();
  try {
    await apply(h, { language: 'zh' }, { scope: 'session' });
    const id = String(++requestId);
    handleAction(h.ctx, config, h.state, h.logger, {
      type: 'config-save', scope: 'settings', requestId: id, sessionId: 'session-1',
      generation: h.state.transitionCoordinator.generation,
      values: {
        session: { fields: { language: { base: 'zh', desired: 'system' } } },
        project: { fields: { language: { base: null, desired: 'zh' } } },
        user: { fields: { language: { base: null, desired: 'en' } } },
      },
    });
    const result = await waitForSettingsSave(h, id);
    assert.equal(result.outcome, 'success');
    assert.deepEqual(result.saved, { user: { language: 'en' }, project: { language: 'zh' }, session: { language: 'system' } });
    assert.deepEqual(h.updates, [{ language: 'en' }]);
    assert.equal(loadWorkspaceSettings(h.dir)?.language, 'zh');
    assert.equal(h.store.explicitSessionScalars().language, 'system');
    assert.equal(h.state.languageEffective, 'system');
  } finally {
    h.dispose();
  }
});

test('an external conflict retains that field while unrelated edits are confirmed', async () => {
  const h = makeHarness();
  try {
    h.liveModel.language = 'zh';
    const id = String(++requestId);
    handleAction(h.ctx, config, h.state, h.logger, {
      type: 'config-save', scope: 'settings', requestId: id, sessionId: 'session-1',
      generation: h.state.transitionCoordinator.generation,
      values: {
        user: { fields: {
          language: { base: null, desired: 'en' },
          presentEnabled: { base: null, desired: false },
        } },
        project: { fields: { language: { base: null, desired: 'system' } } },
      },
    });
    const result = await waitForSettingsSave(h, id);
    assert.equal(result.outcome, 'warning');
    assert.deepEqual(result.saved, { user: { presentEnabled: false }, project: { language: 'system' } });
    assert.deepEqual(h.liveModel, { language: 'zh', presentEnabled: false });
    assert.equal(loadWorkspaceSettings(h.dir)?.language, 'system');
  } finally {
    h.dispose();
  }
});

test('setting recompute errors cannot echo a private value in the full or short receipt', async () => {
  const h = makeHarness();
  try {
    bindTestWindow(h.state, { recomputeConfigs: () => { throw new Error('authorization: Bearer <synthetic-value>'); } });
    const id = String(++requestId);
    handleAction(h.ctx, config, h.state, h.logger, {
      type: 'config-save', scope: 'settings', requestId: id, sessionId: 'session-1',
      generation: h.state.transitionCoordinator.generation,
      values: { session: { fields: { theme: { base: null, desired: 'gruvbox' } } } },
    });
    const result = await waitForSettingsSave(h, id);
    assert.notEqual(result.outcome, 'success');
    assert.doesNotMatch(JSON.stringify(result), /authorization|synthetic-value/i);
  } finally {
    h.dispose();
  }
});

test('partial receipts keep the unconfirmed status and the error code in both languages', async () => {
  const previous = uiLocale();
  for (const locale of ['en', 'zh'] satisfies UiLocale[]) {
    const raw = { theme: 'catppuccin' };
    const code = 'ENAMETOOLONG';
    const error = Object.assign(new Error('could not read the saved theme'), { code });
    let written = false;
    const store = new ConfigStore({
      get: () => ({ ...raw }),
      commitSnapshot: () => {
        if (written) throw error;
        return { revision: 1, section: { ...raw } };
      },
      update: async () => {
        raw.theme = 'default-dark';
        written = true;
      },
    }, () => undefined);
    const h = makeHarness({ store });
    try {
      setUiLocale(locale);
      store.adoptLatest();
      const id = String(++requestId);
      handleAction(h.ctx, config, h.state, h.logger, {
        type: 'config-save', scope: 'settings', requestId: id, sessionId: 'session-1',
        generation: h.state.transitionCoordinator.generation,
        values: {
          user: { fields: { theme: { base: 'catppuccin', desired: 'default-dark' } } },
          session: { fields: { theme: { base: null, desired: 'gruvbox' } } },
        },
      });
      const result = await waitForSettingsSave(h, id);
      assert.equal(raw.theme, 'default-dark');
      assert.equal(result.outcome, 'warning');
      assert.deepEqual(result.saved, { session: { theme: 'gruvbox' } });
      assert.deepEqual(result.unverified, { user: { theme: 'default-dark' } });
      assert.match(String(result.text), /could not read the saved theme/);
      assert.equal(result.compact, locale === 'en'
        ? 'Part saved. Unconfirmed ENAMETOOLONG'
        : '部分已保存，余项待确认 ENAMETOOLONG');
    } finally {
      setUiLocale(previous);
      h.dispose();
    }
  }
});

async function waitForSettingsSave(h: Harness, id: string) {
  for (let tick = 0; tick < 100; tick += 1) {
    const result = h.pushed.map(settlementOf).find(result => result?.requestId === id && result.pending === false);
    if (result) return result;
    await new Promise(resolve => setTimeout(resolve, 5));
  }
  throw new Error(`Missing settings settlement ${id}`);
}


test('display_picker 载荷与 display-apply 都不再触碰 language/startupMode/sessionStartup', async () => {
  const harness = makeHarness();
  try {
    harness.state.displayEffective = resolveDisplayEffective([]);
    const display = buildDisplayPickerControlEvent(harness.state);
    const payload = display.payload as { current: Record<string, unknown>; revision: number } & Record<string, unknown>;
    assert.equal('language' in payload.current, false);
    assert.equal('startupMode' in payload.current, false);
    assert.equal('sessionStartup' in payload.current, false);
    assert.equal('languages' in payload, false);
    assert.equal('startupModes' in payload, false);
    assert.equal('sessionStartups' in payload, false);

    const id = String(++requestId);
    handleAction(harness.ctx, config, harness.state, harness.logger, {
      type: 'config-save', scope: 'display',
      sessionId: harness.state.activeSessionId!,
      generation: harness.state.transitionCoordinator.generation,
      requestId: id,
      values: { project: { fields: { preset: { desired: 'verbose', base: {} } } } },
    });
    assert.equal((await waitForSettingsSave(harness, id)).outcome, 'success');
    assert.equal(readFileSync(join(harness.dir, '.dsh-build', 'settings.yaml'), 'utf8').includes('preset: verbose'), true);
    assert.equal(harness.updates.length, 0, 'display-apply 不写 user 层');
    assert.equal(
      readFileSync(join(harness.dir, '.dsh-build', 'settings.yaml'), 'utf8').includes('language'),
      false,
      'display-apply 不写 language',
    );
  } finally {
    harness.dispose();
  }
});


test('S4 timeline-toggle：真实设置链 save/readback、override、save 失败、not-ready 都不假成功', async () => {
  /** 真实 ConfigStore + user scope live 模型 + 生产同形的 effective/display_config 重算。 */
  const timelineHarness = async (
    opts: { dropUserWrites?: boolean; failUserWrites?: boolean; project?: boolean } = {},
  ): Promise<{ h: Harness; cfg: PluginConfig }> => {
    const h = makeHarness(opts);
    if (opts.project !== undefined) await updateWorkspaceSection(workspaceSettingsPath(h.dir), () => ({ showTimeline: opts.project }));
    const cfg = {
      ...(config as object),
      // 生产由 volatile ref 承载（liveSettingsOf 读同一 user 层回读面）。
      showTimeline: { get: () => h.liveModel.showTimeline as boolean | undefined },
    } as unknown as PluginConfig;
    const timelineEntry = bindTestWindow(h.state, { recomputeConfigs: () => {
      const ws = loadWorkspaceSettings(h.dir);
      const effective =
        h.store.visibilitySession().showTimeline ?? ws?.legacy?.showTimeline ?? (h.liveModel.showTimeline as boolean | undefined) ?? false;
      h.state.showTimelineEffective = effective;
      // 生产 recomputeConfigs 末尾 pushConfigs 重推 effective 快照。
      h.state.native?.pushEvents([
        {
          seq: 0xffffffff,
          kind: 'display_config',
          payload: { timeline: { enabled: effective } },
          control: true,
        },
      ]);
    } });
    assert.ok(timelineEntry !== null);
    timelineEntry!.recomputeConfigs!();
    return { h, cfg };
  };
  const dispatch = async (h: Harness, cfg: PluginConfig): Promise<void> => {
    handleAction(h.ctx, cfg, h.state, h.logger, {
      type: 'timeline-toggle', sessionId: h.state.activeSessionId!,
      generation: h.state.transitionCoordinator.generation, requestId: String(++requestId),
      values: { showTimeline: !(h.state.showTimelineEffective ?? false) },
    });
    await new Promise((resolve) => setTimeout(resolve, 0));
  };
  const lastTimelineResult = (h: Harness) =>
    h.pushed.filter((event) => event.kind === 'timeline_result').at(-1)?.payload as
      | { outcome?: string; enabled?: boolean }
      | undefined;

  // 1) Fullscreen save + readback：唯一 user 层写入，effective 快照重推，成功无 toast。
  {
    const { h, cfg } = await timelineHarness();
    try {
      await dispatch(h, cfg);
      assert.equal(h.liveModel.showTimeline, true, '写入现有 user settings 链');
      assert.equal(h.updates.length, 1);
      const display = h.pushed.filter((event) => event.kind === 'display_config').at(-1);
      assert.deepEqual(
        (display?.payload as { timeline?: { enabled?: boolean } }).timeline,
        { enabled: true },
        'effective readback 经 display_config 回推',
      );
      assert.deepEqual(lastTimelineResult(h), { outcome: 'saved', enabled: true, requestId: String(requestId) });
      assert.equal(
        h.pushed.filter((event) => event.kind === 'command_result').length,
        0,
        '成功不造假 toast（rail 出现即反馈）',
      );
      // Payload-free: the host flips its OWN now-effective true snapshot, so
      // the next identical action must persist false (never a stale mirror).
      await dispatch(h, cfg);
      assert.equal(h.liveModel.showTimeline, false);
      assert.deepEqual(lastTimelineResult(h), { outcome: 'saved', enabled: false, requestId: String(requestId) });
    } finally {
      h.dispose();
    }
  }

  // 2) 高层 override：user 层写入成功，但 project 层仍遮蔽 —— 诚实报告，不假称已开。
  {
    const { h, cfg } = await timelineHarness({ project: false });
    try {
      await dispatch(h, cfg);
      assert.equal(h.liveModel.showTimeline, true, 'user 层确实写入');
      assert.equal(h.state.showTimelineEffective, true);
      assert.equal(loadWorkspaceSettings(h.dir)?.legacy?.showTimeline, false);
      assert.deepEqual(lastTimelineResult(h), { outcome: 'saved', enabled: true, requestId: String(requestId) });
    } finally {
      h.dispose();
    }
  }

  // 3) 宿主静默丢弃（写调用发生、live 未变）→ failed + 回退，不冒充 saved。
  {
    const { h, cfg } = await timelineHarness({ dropUserWrites: true });
    try {
      await dispatch(h, cfg);
      assert.equal(h.updates.length, 1, '写调用发生');
      assert.equal(h.liveModel.showTimeline, undefined, '宿主校验丢弃（live 未变）');
      assert.deepEqual(lastTimelineResult(h), { outcome: 'failed', enabled: false, requestId: String(requestId) });
      const result = h.pushed.filter((event) => event.kind === 'command_result').at(-1);
      assert.match(String((result?.payload as { text?: string } | undefined)?.text ?? ''), /保存结果待确认|save is unconfirmed/);
    } finally {
      h.dispose();
    }
  }

  // 4) 写入抛错 → failed + 回退；不推假 display_config 成功。
  {
    const { h, cfg } = await timelineHarness({ failUserWrites: true });
    try {
      await dispatch(h, cfg);
      assert.equal(h.updates.length, 1, '写尝试发生');
      assert.equal(h.liveModel.showTimeline, undefined);
      assert.deepEqual(lastTimelineResult(h), { outcome: 'failed', enabled: false, requestId: String(requestId) });
      assert.equal(h.state.showTimelineEffective, false);
    } finally {
      h.dispose();
    }
  }

  // 5) 配置服务未就绪（configStore 缺失）→ unavailable + 回退；零写入。
  {
    const { h, cfg } = await timelineHarness();
    try {
      bindTestWindow(h.state, { configStore: null });
      await dispatch(h, cfg);
      assert.equal(h.updates.length, 0, '零写入');
      assert.deepEqual(lastTimelineResult(h), { outcome: 'failed', enabled: false, requestId: String(requestId) });
    } finally {
      h.dispose();
    }
  }

  // 6) TUI 未 ready → 不写、不推、不声称结果（等下一次 ready 的 display_config 校正镜像）。
  {
    const { h, cfg } = await timelineHarness();
    try {
      const pushedBefore = h.pushed.length;
      h.state.tuiReady = false;
      await dispatch(h, cfg);
      assert.equal(h.updates.length, 0);
      assert.equal(h.pushed.length, pushedBefore, 'not-ready action pushes nothing');
      assert.equal(h.state.showTimelineEffective, false);
    } finally {
      h.dispose();
    }
  }
});


test('/settings 与 /config /preferences /prefs 各自注册且共享同一 handler', async () => {
  const registry = new Map<string, { name: string; handler: () => unknown }>();
  const runtime: CommandRuntimeLike = {
    list: () => [...registry.values()] as never,
    register: (def) => {
      registry.set(def.name, def as never);
      return () => registry.delete(def.name);
    },
    async execute(_agent, line: string) {
      const name = line.trim().split(' ')[0]!.slice(1);
      const def = registry.get(name);
      if (def === undefined) return undefined;
      await def.handler();
      return { commandId: `cmd-${name}`, result: { kind: 'success' } } as never;
    },
  };
  const pushed: PresentationEvent[] = [];
  const bridge = new CommandBridge(
    (event) => pushed.push(event),
    () => {},
    {
      displayPickerEvent: () => ({ seq: 0xffffffff, kind: 'display_picker', payload: {}, control: true }),
      statusPickerEvent: () => ({ seq: 0xffffffff, kind: 'status_picker', payload: {}, control: true }),
      screenModeEvent: () => ({ seq: 0xffffffff, kind: 'screen_mode', payload: {}, control: true }),
      expandEvent: () => ({ seq: 0xffffffff, kind: 'expand', payload: {}, control: true }),
      rewindPickerEvent: () => ({ seq: 0xffffffff, kind: 'rewind_picker', payload: {}, control: true }),
      modelPickerEvent: () => ({ seq: 0xffffffff, kind: 'model_picker', payload: {}, control: true }),
      permissionPickerEvent: () => ({ seq: 0xffffffff, kind: 'permission_picker', payload: {}, control: true }),
      settingsPickerEvent: () => ({
        seq: 0xffffffff,
        kind: 'settings_picker',
        payload: buildSettingsPickerPayload({
          values: { language: 'zh', startupMode: 'fullscreen', sessionStartup: 'claim', jobOutputThrottle: '1s' },
          scope: 'user',
          revision: 1,
        }),
        control: true,
      }),
    },
  );
  const agent = { id: 'agent-1' } as never;
  bridge.install({ commands: runtime, on: () => () => false }, agent);
  const names = runtime.list(agent).map((command) => command.name);
  for (const alias of ['settings', 'config', 'preferences', 'prefs']) {
    assert.ok(names.includes(alias), `${alias} 必须注册：${names.join(',')}`);
    const outcome = await bridge.execute({ commands: runtime }, agent, `/${alias}`);
    assert.equal(outcome.kind, 'executed');
  }
  assert.equal(pushed.filter((event) => event.kind === 'settings_picker').length, 4);
});

test('project commits preserve flat settings, serialize different fields, and leave malformed bytes intact', async () => {
  const h = makeHarness();
  const file = workspaceSettingsPath(h.dir);
  try {
    mkdirSync(dirname(file), { recursive: true });
    writeFileSync(file, 'language: zh\nshowTimeline: true\nother: keep\n');
    await Promise.all([
      updateWorkspaceSection(file, () => ({ jobOutputThrottle: '10s' })),
      updateWorkspaceSection(file, () => ({ startupMode: 'minimal' })),
    ]);
    assert.equal(loadWorkspaceSettings(h.dir)?.language, 'zh');
    assert.equal(loadWorkspaceSettings(h.dir)?.legacy?.showTimeline, true);
    assert.match(readFileSync(file, 'utf8'), /other: keep/);
    assert.equal(loadWorkspaceSettings(h.dir)?.jobOutputThrottle, '10s');
    assert.equal(loadWorkspaceSettings(h.dir)?.startupMode, 'minimal');
    const bad = 'language: [\n';
    writeFileSync(file, bad);
    await apply(h, { language: 'en' }, { scope: 'project' });
    assert.equal(readFileSync(file, 'utf8'), bad);
    assert.deepEqual(h.store.languageSession(), {});
    assert.deepEqual(h.updates, []);
  } finally {
    h.dispose();
  }
});

test('an unsettled write keeps its place after timeout and ignores stale intent on settlement', async () => {
  const persisted: Record<string, unknown> = {};
  const written: object[] = [];
  const results: SettingsSettlement[] = [];
  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  let started!: () => void;
  const firstWrite = new Promise<void>((resolve) => { started = resolve; });
  const store = new ConfigStore({
    documentPath: 'settings-test-held',
    get: () => ({ ...persisted }),
    readUserSection: () => ({ ...persisted }),
    update: async (patch) => {
      written.push(patch);
      if (written.length === 1) {
        started();
        await gate;
      }
      Object.assign(persisted, patch);
    },
  }, () => undefined);
  const h = makeHarness({ store });
  try {
    const token = deliveryToken(h.state);
    assert.ok(token.identity);
    const address = { sessionId: token.identity.sessionId, generation: token.generation };
    commitSettings(h.state, { ...address, requestId: '1', scope: 'user', patch: { language: 'zh' } },
      token, (result) => results.push(result), 5);
    await firstWrite;
    await new Promise((resolve) => setTimeout(resolve, 15));
    assert.deepEqual(results, [{ saved: {}, unconfirmed: true, pending: true }]);
    const next = new Promise<SettingsSettlement>((resolve) => {
      commitSettings(h.state, { ...address, requestId: '2', scope: 'user', patch: { language: 'en' } }, token, resolve);
    });
    await new Promise<void>((resolve) => setImmediate(resolve));
    assert.deepEqual(written, [{ language: 'zh' }]);
    release();
    assert.deepEqual(await next, { saved: { language: 'en' }, unconfirmed: false });
    assert.deepEqual(written, [{ language: 'zh' }, { language: 'en' }]);
    assert.equal(results.length, 1);
    assert.deepEqual(store.languageSession(), {}, 'the confirmed inherited value removes the override');
  } finally {
    release();
    h.dispose();
  }
});

test('appearance commits merge edited items and keep the originating preview under a project preset', async () => {
  const h = makeHarness();
  const file = workspaceSettingsPath(h.dir);
  const raw = {
    display: { preset: 'verbose', items: { tools: false }, overrides: { thinking: false } as Record<string, boolean> },
    status: { items: { llmTime: false } },
  };
  let writes = 0;
  const store = new ConfigStore({
    get: () => structuredClone(raw),
    readUserSection: () => structuredClone(raw),
    update: async (patch) => {
      writes += 1;
      const display = Object.getOwnPropertyDescriptor(patch, 'display')?.value;
      const status = Object.getOwnPropertyDescriptor(patch, 'status')?.value;
      if (display) Object.assign(raw.display.overrides, display.overrides);
      if (status) Object.assign(raw.status.items, status.items);
      h.state.liveSessions?.get(h.state.activeSessionId!)?.recomputeConfigs?.();
    },
    replaceDisplayPreset: async (preset) => {
      writes += 1;
      raw.display.preset = preset;
      raw.display.overrides = {};
    },
  }, () => h.dir);
  try {
    await updateWorkspaceSection(file, () => ({ display: { preset: 'debug' }, status: { items: { llmTime: true } } }));
    const projectBefore = readFileSync(file, 'utf8');
    const other = new ConfigStore(store.userSettings, () => h.dir);
    bindTestWindow(h.state, { configStore: store, recomputeConfigs: () => {
      h.state.displayEffective = resolveDisplayEffective([store.displayUser(), store.displayProject() ?? {}, store.displaySession()]);
      h.state.statusEffective = resolveStatusEffective([store.statusUser(), store.statusProject() ?? {}, store.statusSession()]);
    } });
    const send = async (surface: 'display' | 'status', desired: Record<string, string | boolean>) => {
      const event = surface === 'display' ? buildDisplayPickerControlEvent(h.state) : buildStatusPickerControlEvent(h.state);
      const { scopeValues } = event.payload as { revision: number; scopeValues: { user: { explicit: import('../src/types.js').JsonValue } } };
      const id = String(++requestId);
      handleAction(h.ctx, config, h.state, h.logger, {
        type: 'config-save', scope: surface, requestId: id,
        sessionId: h.state.activeSessionId!, generation: h.state.transitionCoordinator.generation,
        values: { user: { fields: Object.fromEntries(Object.entries(desired).map(([key, value]) => [
          key, { desired: value, base: scopeValues.user.explicit },
        ])) } },
      });
      return waitForSettingsSave(h, id);
    };
    await Promise.all([send('display', { tools: false }), send('status', { llmTime: false, context: false })]);
    assert.equal(writes, 2, 'the synchronous projection did not repeat either commit');
    assert.deepEqual(raw.display, { preset: 'verbose', items: { tools: false }, overrides: { thinking: false, tools: false } });
    assert.deepEqual(raw.status.items, { context: false, llmTime: false });
    assert.equal(h.state.displayEffective?.items.tools, false);
    assert.equal(h.state.statusEffective?.llmTime, false);
    assert.equal(resolveDisplayEffective([other.displayUser(), other.displayProject() ?? {}]).items.tools, true);
    assert.equal(readFileSync(file, 'utf8'), projectBefore);
    await send('display', { preset: 'default' });
    assert.deepEqual(raw.display.overrides, {});
    assert.equal(h.state.displayEffective?.preset, 'default');
    assert.equal(readFileSync(file, 'utf8'), projectBefore);
  } finally {
    h.dispose();
  }
});

test('a confirmed save updates a switched-away live session without reopening its settings panel', async () => {
  const h = makeHarness();
  let release!: () => void;
  let begin!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const started = new Promise<void>((resolve) => { begin = resolve; });
  const live: Record<string, unknown> = { language: 'en' };
  const store = new ConfigStore({
    get: () => live,
    readUserSection: () => live,
    update: async (patch) => {
      begin();
      await gate;
      Object.assign(live, patch);
    },
    documentPath: 'settings-test-switch',
  }, () => h.dir);
  try {
    await updateWorkspaceSection(workspaceSettingsPath(h.dir), () => ({ language: 'zh' }));
    const source = bindTestWindow(h.state, { configStore: store })!;
    const token = deliveryToken(h.state);
    assert.ok(token.identity);
    const results: SettingsSettlement[] = [];
    commitSettings(h.state, { ...token.identity, generation: token.generation, requestId: '1',
      scope: 'user', patch: { language: 'en' },
    }, token, (result) => results.push(result));
    await started;
    const destination = bindTestWindow(h.state, {
      sessionId: 'another-session',
      configStore: new ConfigStore(null, () => undefined),
      recomputeConfigs: () => assert.fail('the destination must not receive the source completion'),
    })!;
    release();
    await new Promise<void>((resolve) => setImmediate(resolve));
    assert.equal(h.state.liveSessions?.get(source.sessionId), source);
    assert.deepEqual(store.languageSession(), { language: 'en' });
    assert.deepEqual(destination.configStore?.languageSession(), {});
    assert.deepEqual(results, []);
  } finally {
    release();
    h.dispose();
  }
});

test('a concurrent write to a different user field retries once without losing that field', async () => {
  const persisted: Record<string, unknown> = { language: 'zh' };
  let revision = 7;
  const attempts: (number | undefined)[] = [];
  const store = new ConfigStore({
    documentPath: 'settings-test-conflict',
    get: () => ({ ...persisted }),
    commitSnapshot: () => ({ revision, section: { ...persisted } }),
    update: async (patch, expected) => {
      attempts.push(expected);
      if (attempts.length === 1) {
        persisted.jobOutputThrottle = '3s';
        revision += 1;
        throw Object.assign(new Error('concurrent profile write'), { code: 'SETTINGS_CONFLICT' });
      }
      Object.assign(persisted, patch);
      revision += 1;
    },
  }, () => undefined);
  const h = makeHarness({ store });
  try {
    await apply(h, { language: 'en' });
    assert.deepEqual(attempts, [7, 8]);
    assert.deepEqual(persisted, { language: 'en', jobOutputThrottle: '3s' });
    assert.deepEqual(store.languageSession(), {});
  } finally {
    h.dispose();
  }
});

test('late success applies the original choice after waiting', async () => {
  const h = makeHarness();
  const raw = { language: 'zh' };
  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const store = new ConfigStore({
    get: () => ({ ...raw }),
    readUserSection: () => ({ ...raw }),
    update: async (patch) => { await gate; Object.assign(raw, patch); },
    documentPath: 'settings-test-late-success',
  }, () => h.dir);
  try {
    await updateWorkspaceSection(workspaceSettingsPath(h.dir), () => ({ language: 'zh' }));
    bindTestWindow(h.state, { configStore: store });
    const token = deliveryToken(h.state);
    assert.ok(token.identity);
    const results: SettingsSettlement[] = [];
    const finished = new Promise<void>((resolve) => {
      commitSettings(h.state, { ...token.identity, generation: token.generation, requestId: '1',
        scope: 'user', patch: { language: 'en' },
      }, token, (result) => {
        results.push(result);
        if (!result.pending) resolve();
      }, 5);
    });
    await new Promise((resolve) => setTimeout(resolve, 15));
    assert.deepEqual(results, [{ saved: {}, unconfirmed: true, pending: true }]);
    assert.deepEqual(store.languageSession(), {});
    release();
    await finished;
    assert.deepEqual(results.at(-1), { saved: { language: 'en' }, unconfirmed: false });
    assert.deepEqual(store.languageSession(), { language: 'en' });
    assert.equal(loadWorkspaceSettings(h.dir)?.language, 'zh');
  } finally {
    release();
    h.dispose();
  }
});

test('only changing the same persistent field expires its automatic session override', () => {
  const raw: Record<string, unknown> = { language: 'en', jobOutputThrottle: '3s' };
  const store = new ConfigStore({
    get: () => raw,
    readUserSection: () => ({ ...raw }),
    update: async () => {},
  }, () => undefined);

  // The live resolved config was still shadowing this confirmed save.
  raw.language = 'zh';
  store.applyScalarSettings({ language: 'en' }, 'user');
  raw.language = 'en';
  raw.jobOutputThrottle = '10s';
  store.reconcileScalarSettings({ language: 'zh' });
  assert.deepEqual(store.languageSession(), { language: 'en' });

  raw.language = 'system';
  store.reconcileScalarSettings({ language: 'zh' });
  assert.deepEqual(store.languageSession(), {});

  store.applyScalarSettings({ language: 'en' }, 'session');
  raw.language = 'zh';
  store.reconcileScalarSettings({ language: 'zh' });
  assert.deepEqual(store.languageSession(), { language: 'en' });
});

test('a rejected write does not apply a value already present in its target layer', async () => {
  const h = makeHarness();
  const store = new ConfigStore({
    get: () => ({ language: 'en' }),
    readUserSection: () => ({ language: 'en' }),
    update: async () => { throw new Error('rejected'); },
    documentPath: 'settings-test-rejection',
  }, () => h.dir);
  try {
    await updateWorkspaceSection(workspaceSettingsPath(h.dir), () => ({ language: 'zh' }));
    bindTestWindow(h.state, { configStore: store });
    await apply(h, { language: 'en' });
    assert.deepEqual(store.languageSession(), {});
    const picker = h.pushed.filter((event) => event.kind === 'config_save_result').at(-1);
    assert.match(JSON.stringify(picker?.payload), /rejected/);
  } finally {
    h.dispose();
  }
});

test('a shared saved value appears in B without changing its session until adoption', () => {
  const h = makeHarness();
  try {
    let section = { language: 'en', status: { items: { workdir: false, model: false } } };
    const scope = {
      get: () => ({ language: 'en' }),
      commitSnapshot: () => ({ revision: 1, base: {}, section: structuredClone(section) }),
      update: async () => {},
    };
    const writer = new ConfigStore(scope, () => h.dir);
    const reader = new ConfigStore(scope, () => h.dir);
    writer.adoptLatest();
    reader.adoptLatest();
    section.status.items.workdir = true;
    writer.applyStatusSettings({ items: { workdir: true } }, 'user');
    assert.equal(writer.current?.status.workdir, true);
    assert.equal(reader.readSavedUserSettings().resolved.statusPatch.items?.workdir, true);
    assert.equal(reader.current?.status.workdir, false);

    section = { language: 'zh', status: { items: { workdir: true, model: true } } };
    reader.applyStatusSettings({ items: { model: true } }, 'user');
    assert.deepEqual(
      [reader.current?.status.workdir, reader.current?.status.model, reader.current?.language],
      [false, true, 'en'],
    );
    assert.equal(reader.adoptLatest(), true);
    assert.equal(reader.current?.status.workdir, true);
    assert.equal(reader.current?.language, 'zh');
    assert.equal(reader.adoptLatest(), false);
  } finally {
    h.dispose();
  }
});

test('failed Profile or project reads leave adopted settings and session choices intact', async () => {
  const h = makeHarness();
  const file = workspaceSettingsPath(h.dir);
  let readFailure = false;
  const scope = {
    get: () => ({}),
    commitSnapshot: () => {
      if (readFailure) throw new Error('Bad profile YAML');
      return { revision: 2, base: {}, section: { language: 'en', presentEnabled: false } };
    },
    update: async () => {},
  };
  const store = new ConfigStore(scope, () => h.dir);
  try {
    await updateWorkspaceSection(file, () => ({ jobOutputThrottle: '3s' }));
    store.adoptLatest();
    store.applyScalarSettings({ language: 'zh' }, 'session');
    const before = structuredClone(store.current);
    writeFileSync(file, 'language: [\n');
    assert.throws(() => store.adoptLatest());
    assert.deepEqual(store.current, before);

    rmSync(file);
    readFailure = true;
    assert.throws(() => store.adoptLatest(), /Bad profile YAML/);
    assert.deepEqual(store.current, before);

    readFailure = false;
    assert.equal(store.adoptLatest(), true);
    assert.equal(store.current?.language, 'zh');
    assert.equal(store.current?.jobOutputThrottle, '1s');
    assert.equal(store.current?.presentEnabled, false);
  } finally {
    h.dispose();
  }
});

test('only reduced output noise crosses windows while other settings wait for adoption', async () => {
  const h = makeHarness();
  const section = { jobOutputThrottle: '1s', presentEnabled: true };
  const scope = {
    get: () => section,
    commitSnapshot: () => ({ revision: 3, base: {}, section: { ...section } }),
    update: async () => {},
  };
  const defaults = new ConfigStore(scope, () => join(h.dir, 'other-project'));
  const project = new ConfigStore(scope, () => h.dir);
  const conversation = new ConfigStore(scope, () => h.dir);
  try {
    defaults.adoptLatest();
    conversation.adoptLatest();
    conversation.applyScalarSettings({ jobOutputThrottle: '1s' }, 'session');
    await updateWorkspaceSection(workspaceSettingsPath(h.dir), () => ({ jobOutputThrottle: '1s' }));
    project.adoptLatest();
    section.presentEnabled = false;
    section.jobOutputThrottle = '3s';
    assert.equal(defaults.observeNoiseReduction(), true);
    assert.equal(project.observeNoiseReduction(), false);
    assert.equal(conversation.observeNoiseReduction(), false);
    assert.equal(defaults.current?.jobOutputThrottle, '3s');
    assert.equal(defaults.current?.presentEnabled, true);
    section.jobOutputThrottle = '1s';
    assert.equal(defaults.observeNoiseReduction(), false);
    assert.equal(defaults.current?.jobOutputThrottle, '3s');
    section.jobOutputThrottle = 'off';
    assert.equal(defaults.observeNoiseReduction(), true);
    section.jobOutputThrottle = '10s';
    assert.equal(defaults.observeNoiseReduction(), false);
    assert.equal(defaults.current?.jobOutputThrottle, 'off');
    rmSync(workspaceSettingsPath(h.dir));
    defaults.adoptLatest();
    assert.equal(defaults.current?.jobOutputThrottle, '10s');
    assert.equal(defaults.current?.presentEnabled, false);
  } finally {
    h.dispose();
  }
});

test('a confirmed user save under a project override can follow a later reduction after project removal', async () => {
  const h = makeHarness();
  const file = workspaceSettingsPath(h.dir);
  try {
    await updateWorkspaceSection(file, () => ({ jobOutputThrottle: '10s' }));
    h.store.adoptLatest();
    await apply(h, { jobOutputThrottle: '3s' });
    assert.equal(h.liveModel.jobOutputThrottle, '3s');
    assert.equal(h.store.current?.jobOutputThrottle, '3s');
    assert.equal(h.store.current?.sources.jobOutputThrottle, undefined, 'automatic user value');
    h.store.observeNoiseReduction(); // The window also sees its own document update.

    h.liveModel.jobOutputThrottle = 'off';
    assert.equal(h.store.observeNoiseReduction(), false, 'project override still exists');
    assert.equal(h.store.current?.jobOutputThrottle, '3s');
    h.liveModel.jobOutputThrottle = '1s';
    assert.equal(h.store.observeNoiseReduction(), false, 'shortening cannot follow a receipt');
    // Removing just this field lifts the exception. The other project setting still waits.
    writeFileSync(file, 'language: en\n');
    assert.equal(h.store.observeNoiseReduction(), false, 'the same saved value is not a new reduction');
    h.liveModel.jobOutputThrottle = 'off';
    assert.equal(h.store.observeNoiseReduction(), true);
    assert.equal(h.store.current?.jobOutputThrottle, 'off');
    assert.equal(h.store.current?.language, 'system');
    h.liveModel.jobOutputThrottle = '3s';
    assert.equal(h.store.observeNoiseReduction(), false);
    assert.equal(h.store.observeNoiseReduction(), false, 'an unrelated later update cannot enable notices');
    assert.equal(h.store.current?.jobOutputThrottle, 'off');

    h.store.adoptLatest();
    assert.equal(h.store.current?.jobOutputThrottle, '3s');
    assert.equal(h.store.current?.language, 'en');

    writeFileSync(file, 'language: [\n');
    h.liveModel.jobOutputThrottle = '10s';
    assert.throws(() => h.store.observeNoiseReduction(), 'a failed read cannot establish project absence');
    assert.equal(h.store.current?.jobOutputThrottle, '3s');
    writeFileSync(file, 'language: en\n');
    assert.equal(h.store.observeNoiseReduction(), false, 'the same saved value is not a new reduction');
  } finally {
    h.dispose();
  }
});

test('project writes merge unrelated status items and reject a stale item or display preset', async () => {
  const h = makeHarness();
  const file = workspaceSettingsPath(h.dir);
  try {
    await updateWorkspaceSection(file, () => ({
      status: { items: { workdir: false, model: false } },
      display: { preset: 'default', overrides: {} },
    }));
    const baseline = h.store.readProjectSection();
    await updateWorkspaceSection(file, () => ({
      status: { items: { workdir: true, model: false } },
      display: { preset: 'default', overrides: { thinking: false } },
    }));
    const save = (patch: {
      status?: { items: { model?: boolean; workdir?: boolean } };
      display?: { preset: 'verbose' };
    }) => new Promise<SettingsSettlement>((resolve) => {
      const token = deliveryToken(h.state);
      assert.ok(token.identity);
      commitSettings(h.state, {
        sessionId: token.identity.sessionId!,
        generation: token.generation,
        requestId: String(++requestId),
        scope: 'project',
        patch,
        baseline,
      }, token, (settlement) => { if (!settlement.pending) resolve(settlement); });
    });
    assert.deepEqual((await save({ status: { items: { model: true } } })).saved, { status: { items: { model: true } } });
    assert.equal((await save({ status: { items: { workdir: false } } })).error instanceof Error, true);
    assert.equal((await save({ display: { preset: 'verbose' } })).error instanceof Error, true);
    assert.deepEqual(loadWorkspaceSettings(h.dir)?.status?.items, { workdir: true, model: true });
    assert.deepEqual(loadWorkspaceSettings(h.dir)?.display, {
      preset: 'default', overrides: { thinking: false },
    });
  } finally {
    h.dispose();
  }
});

test('Profile retries verify a committed theme without another write or weakening a fresh conflict', async () => {
  for (const failurePoint of ['host update', 'client readback']) {
    const raw: Record<string, unknown> = { theme: 'catppuccin' };
    const denied = new Error('permission denied reading the Profile');
    const writes: object[] = [];
    let accessible = true;
    const store = new ConfigStore({
      get: () => ({ ...raw }),
      commitSnapshot: () => {
        if (!accessible) throw denied;
        return { revision: writes.length, section: { ...raw } };
      },
      update: async (patch) => {
        writes.push(patch);
        Object.assign(raw, patch);
        accessible = false;
        if (failurePoint === 'host update') throw denied;
      },
    }, () => undefined);
    const h = makeHarness({ store });
    try {
      store.adoptLatest();
      const dark = { base: 'catppuccin', desired: 'default-dark' };
      const save = (field: ConfigSaveField) => {
        const id = String(++requestId);
        handleAction(h.ctx, config, h.state, h.logger, {
          type: 'config-save', scope: 'settings', requestId: id,
          sessionId: 'session-1',
          generation: h.state.transitionCoordinator.generation,
          values: { user: { fields: { theme: field } } },
        });
        return waitForSettingsSave(h, id);
      };

      const unknown = await save(dark);
      assert.deepEqual(unknown.saved, {});
      assert.deepEqual(unknown.unverified, { user: { theme: 'default-dark' } });
      assert.match(String(unknown.text), /permission denied/);
      assert.equal(raw.theme, 'default-dark');
      accessible = true;

      const confirmed = await save(dark);
      assert.deepEqual(confirmed.saved, { user: { theme: 'default-dark' } });
      assert.equal(confirmed.outcome, 'success');
      assert.deepEqual(writes, [{ theme: 'default-dark' }]);
      assert.equal(store.current?.theme, 'default-dark');

      const pending = { base: 'default-dark', desired: 'nord' };
      assert.deepEqual((await save(pending)).unverified, { user: { theme: 'nord' } });
      const newer = { base: 'default-dark', desired: 'gruvbox' };
      raw.theme = newer.desired;
      accessible = true;
      const external = await save(newer);
      assert.deepEqual(external.saved, {}, 'a newer matching target may belong to another writer');
      assert.equal(external.outcome, 'error');
      assert.equal(writes.length, 2);
    } finally {
      h.dispose();
    }
  }
});

test('Profile resolves an actual readback after host update throws', async () => {
  for (const observed of ['default-dark', 'catppuccin', 'nord']) {
    const raw = { theme: 'catppuccin' };
    let writes = 0;
    const store = new ConfigStore({
      get: () => ({ ...raw }),
      commitSnapshot: () => ({ revision: writes, section: { ...raw } }),
      update: async (patch) => {
        writes++;
        assert.deepEqual(patch, { theme: writes === 1 ? 'default-dark' : 'gruvbox' });
        if (writes === 1) {
          raw.theme = observed;
          throw new Error('failed in host settings update');
        }
        raw.theme = 'gruvbox';
      },
    }, () => undefined);
    const h = makeHarness({ store });
    try {
      store.adoptLatest();
      const save = (field: ConfigSaveField) => {
        const id = String(++requestId);
        handleAction(h.ctx, config, h.state, h.logger, {
          type: 'config-save', scope: 'settings', requestId: id, sessionId: 'session-1',
          generation: h.state.transitionCoordinator.generation,
          values: { user: { fields: { theme: field } } },
        });
        return waitForSettingsSave(h, id);
      };
      const first = await save({ base: 'catppuccin', desired: 'default-dark' });
      assert.equal(raw.theme, observed);
      assert.equal(writes, 1);
      assert.equal(first.unverified, undefined);
      if (observed === 'default-dark') {
        assert.deepEqual(first.saved, { user: { theme: 'default-dark' } });
        assert.equal(first.outcome, 'success');
        const next = await save({ base: 'default-dark', desired: 'gruvbox' });
        assert.deepEqual(next.saved, { user: { theme: 'gruvbox' } });
        assert.equal(raw.theme, 'gruvbox');
        assert.equal(writes, 2);
      } else {
        assert.deepEqual(first.saved, {});
        assert.equal(first.outcome, 'error');
        assert.match(String(first.text), observed === 'nord' ? /changed elsewhere|已在别处更改/ : /failed in host settings update/);
      }
    } finally {
      h.dispose();
    }
  }
});

test('rapid edits advance only confirmed fields for the original destination', async () => {
  const h = makeHarness();
  try {
    h.store.applyScalarSettings({ language: 'en' }, 'session');
    const first = requestId + 1;
    const send = (scope: 'session' | 'user', base: string | null, desired: string) => {
      const id = String(++requestId);
      handleAction(h.ctx, config, h.state, h.logger, {
        type: 'config-save', scope: 'settings', requestId: id, sessionId: 'session-1',
        generation: h.state.transitionCoordinator.generation,
        values: { [scope]: { ...(Number(id) > first && { pendingFrom: first }), fields: { language: { base, desired } } } },
      });
      return id;
    };
    const ids = [send('user', null, 'zh'), send('session', 'en', 'system'),
      send('session', 'en', 'zh'), send('user', null, 'en')];
    for (const id of ids) assert.equal((await waitForSettingsSave(h, id)).outcome, 'success');
    assert.deepEqual(h.updates, [{ language: 'zh' }, { language: 'en' }]);
    assert.equal(h.store.explicitSessionScalars().language, undefined);
    h.liveModel.language = 'system';
    const external = send('user', null, 'zh');
    assert.equal((await waitForSettingsSave(h, external)).outcome, 'error');
    assert.equal(h.liveModel.language, 'system');
  } finally {
    h.dispose();
  }
});

test('queued project edits use the admitted path and skip adoption after the source is removed', async () => {
  const h = makeHarness();
  const replacement = mkdtempSync(join(tmpdir(), 'settings-new-project-'));
  let cwd = h.dir;
  let release!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  const raw: Record<string, unknown> = {};
  const source = new ConfigStore({
    get: () => raw, readUserSection: () => ({ ...raw }),
    update: async patch => { await gate; Object.assign(raw, patch); },
  }, () => cwd);
  try {
    source.applyScalarSettings({ theme: 'gruvbox' }, 'session');
    const entry = bindTestWindow(h.state, { configStore: source })!;
    const ids = (['user', 'project', 'session'] as const).map(scope => {
      const id = String(++requestId);
      handleAction(h.ctx, config, h.state, h.logger, {
        type: 'config-save', scope: 'settings', sessionId: entry.sessionId, generation: 0,
        requestId: id, values: { [scope]: { fields: { theme: { base: null, desired: 'nord' } } } },
      });
      return id;
    });
    await new Promise<void>(resolve => setImmediate(resolve));
    cwd = replacement;
    bindTestWindow(h.state, { sessionId: 'B', configStore: new ConfigStore(null, () => replacement) });
    h.state.liveSessions!.delete(entry.sessionId);
    release();
    const results = await Promise.all(ids.map(id => waitForSettingsSave(h, id)));
    assert.deepEqual(results.map(r => r.outcome), ['success', 'success', 'error']);
    assert.ok(results.every(r => r.sessionId === entry.sessionId && r.generation === 0));
    assert.equal(raw.theme, 'nord');
    assert.equal(loadWorkspaceSettings(h.dir)?.theme, 'nord');
    assert.equal(loadWorkspaceSettings(replacement), null);
    assert.equal(source.current, null);
    assert.deepEqual(source.explicitSessionScalars(), { theme: 'gruvbox' });
    assert.deepEqual(currentLiveEntryOf(h.state)?.configStore?.explicitSessionScalars(), {});
  } finally {
    release();
    h.dispose();
    rmSync(replacement, { recursive: true, force: true });
  }
});

test('two windows race on the same project file: one conflicting field loses and unrelated fields survive', async () => {
  const a = makeHarness();
  const b = makeHarness({ store: new ConfigStore(null, () => a.dir) });
  const write = (h: Harness, fields: Record<string, ConfigSaveField>) => {
    const id = String(++requestId);
    handleAction(h.ctx, config, h.state, h.logger, {
      type: 'config-save', scope: 'settings', sessionId: 'session-1', generation: 0, requestId: id,
      values: { project: { fields } },
    });
    return waitForSettingsSave(h, id);
  };
  try {
    const [first, second] = await Promise.all([
      write(a, { theme: { base: null, desired: 'nord' } }),
      write(b, { theme: { base: null, desired: 'gruvbox' }, language: { base: null, desired: 'en' } }),
    ]);
    assert.equal(first.outcome, 'success');
    assert.equal(second.outcome, 'warning');
    assert.deepEqual(second.saved, { project: { language: 'en' } });
    assert.deepEqual(loadWorkspaceSettings(a.dir), { theme: 'nord', language: 'en' });
  } finally { a.dispose(); b.dispose(); }
});

test('display preset and item edits chain through the project file and preserve a competing override', async () => {
  const h = makeHarness();
  const first = requestId + 1;
  const send = (fields: Record<string, ConfigSaveField>) => {
    const id = String(++requestId);
    handleAction(h.ctx, config, h.state, h.logger, {
      type: 'config-save', scope: 'display', sessionId: 'session-1', generation: 0, requestId: id,
      values: { project: { fields, ...(Number(id) > first && { pendingFrom: first }) } },
    });
    return waitForSettingsSave(h, id);
  };
  const file = workspaceSettingsPath(h.dir);
  try {
    const [preset, item] = await Promise.all([
      send({ preset: { base: {}, desired: 'verbose' } }),
      send({ thinking: { base: {}, desired: false } }),
    ]);
    assert.equal(preset.outcome, 'success');
    assert.equal(item.outcome, 'success');
    const saved = readWorkspaceSection(file).display;
    assert.deepEqual(saved, { preset: 'verbose', overrides: { thinking: false } });
    await updateWorkspaceSection(file, () => ({ display: { preset: 'verbose', overrides: { thinking: false, tools: false } } }));
    const conflict = await send({ preset: { base: {}, desired: 'debug' } });
    assert.equal(conflict.outcome, 'error');
    assert.deepEqual(readWorkspaceSection(file).display, { preset: 'verbose', overrides: { thinking: false, tools: false } });
  } finally { h.dispose(); }
});

test('a verified profile write remains saved when the active window fails to refresh', async () => {
  const h = makeHarness();
  try {
    bindTestWindow(h.state, { recomputeConfigs: () => { throw new Error('refresh fixture'); } });
    await apply(h, { language: 'en' });
    const result = h.pushed.map(settlementOf).filter(Boolean).at(-1);
    assert.deepEqual(result?.saved, { user: { language: 'en' } });
    assert.equal(result?.outcome, 'warning');
    assert.match(String(result?.text), /refresh fixture/);
    assert.deepEqual(h.updates, [{ language: 'en' }]);
  } finally { h.dispose(); }
});

test('unload drops queued writes while an admitted host write finishes without adoption or delivery', async () => {
  const h = makeHarness();
  const raw: Record<string, unknown> = {};
  const writes: object[] = [];
  let release!: () => void;
  const gate = new Promise<void>(resolve => { release = resolve; });
  const store = new ConfigStore({
    get: () => raw, readUserSection: () => ({ ...raw }),
    update: async patch => { writes.push(patch); await gate; Object.assign(raw, patch); },
  }, () => h.dir);
  try {
    store.applyScalarSettings({ theme: 'gruvbox' }, 'session');
    bindTestWindow(h.state, { configStore: store });
    for (const desired of ['default-dark', 'nord']) {
      handleAction(h.ctx, config, h.state, h.logger, {
        type: 'config-save', scope: 'settings', sessionId: 'session-1', generation: 0, requestId: String(++requestId),
        values: { user: { fields: { theme: { base: null, desired } } } },
      });
    }
    await new Promise<void>(resolve => setImmediate(resolve));
    assert.equal(writes.length, 1);
    h.state.disposed = true;
    release();
    await new Promise<void>(resolve => setImmediate(resolve));
    assert.deepEqual(raw, { theme: 'default-dark' });
    assert.equal(writes.length, 1);
    assert.deepEqual(store.explicitSessionScalars(), { theme: 'gruvbox' });
    assert.deepEqual(h.pushed, []);
  } finally { release(); h.dispose(); }
});
