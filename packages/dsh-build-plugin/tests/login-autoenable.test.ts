/**
 * 自动启用三条门槛 + 撤销 + 四格矩阵（13d 的 TS 切片）：
 *
 * - 三条门槛**逐条**构造反例断言不写：
 *   ① `authorized` 非本次尝试发起（外来的 `authorization/settled`）→ 不写；
 *   ② 尝试前该 record 已存在 → 不写（收窄：宿主 record-updated 对同值
 *      写入也发事件，不再作「值不同」实证；基线读失败也不写——fail-closed）；
 *   ③ 写前重读 profile 已存在 → 不写。
 * - 撤销自动启用：恰好删我们写的那个 profile 键与归属标记，不碰用户其它
 *   字段（mutate 的 unset 路径 op；`update` 深合并删不掉键）。
 * - 四格半成功矩阵逐格断言文案与恢复动作，且没有任何一格被报成完全成功
 *   或完全失败（①失败 / ①成②败 / ②成③败 / 全成）。
 *
 * 桥级测试（门槛①）直接构造 LoginBridge（先例 tests/login-secret.test.ts），
 * autoEnable 注入镜像生产接线（lifecycle.loginBegin：settings 在场才构造
 * LoginProfileEnabler）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Logger } from '@deepseek-ai/cordis';
import { AuthorizationDeclinedError } from '@deepseek-ai/dsh-authorization';

import { setUiLocale, t } from '../src/i18n.js';
import { loginRowFromRowId, loginRowId } from '../src/login.js';
import { LoginBridge } from '../src/login-bridge.js';
import type { LoginBeginAuthorizationSeam, LoginBeginRequest, LoginInteraction } from '../src/login-bridge.js';
import { LoginProfileEnabler } from '../src/login-profile.js';
import type { LoginAutoEnableInput, LoginProfileSettingsSeam } from '../src/login-profile.js';

setUiLocale('zh');

const FLOW_KEY = 'llm-pi-ai/openrouter';
const CATALOG_ID = 'openrouter';
const FLOW_ROW_ID = loginRowId({
  provider: CATALOG_ID,
  source: 'llm-pi-ai',
  refOrKey: CATALOG_ID,
  method: 'api-key',
});


const CONFLICT = Object.assign(new Error('probe: settings changed elsewhere'), { code: 'SETTINGS_CONFLICT' });

type Json = Record<string, unknown>;

function deepClone(value: Json): Json {
  return JSON.parse(JSON.stringify(value)) as Json;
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

class FakeSettings implements LoginProfileSettingsSeam {
  revision = new Map<string, number>();
  user = new Map<string, Json>();
  updatePlan = new Map<string, unknown[]>();
  mutatePlan = new Map<string, unknown[]>();
  updateCalls: { ns: string; patch: Json; expectedRevision: number | undefined }[] = [];
  mutateCalls: { ns: string; ops: { op: string; path: readonly string[] }[]; expectedRevision: number | undefined }[] = [];

  describe() {
    const namespaces = new Set<string>([...this.revision.keys(), ...this.user.keys()]);
    return [...namespaces].map((ns) => ({
      ns,
      value: deepClone(this.user.get(ns) ?? {}),
      user: deepClone(this.user.get(ns) ?? {}),
      revision: this.revision.get(ns) ?? 0,
    }));
  }

  async update(ns: string, patch: object, expectedRevision?: number): Promise<void> {
    this.updateCalls.push({ ns, patch: deepClone(patch as Json), expectedRevision });
    const call = this.updateCalls.filter((entry) => entry.ns === ns).length;
    const plan = this.updatePlan.get(ns);
    if (plan !== undefined && plan[call - 1] !== undefined) throw plan[call - 1];
    if (expectedRevision !== undefined && (this.revision.get(ns) ?? 0) !== expectedRevision) throw CONFLICT;
    this.user.set(ns, deepMerge(this.user.get(ns) ?? {}, patch as Json));
    this.revision.set(ns, (this.revision.get(ns) ?? 0) + 1);
  }

  async mutate(
    ns: string,
    ops: readonly { op: 'set' | 'unset'; path: readonly string[]; value?: unknown }[],
    expectedRevision?: number,
  ): Promise<void> {
    this.mutateCalls.push({ ns, ops: ops.map((op) => ({ op: op.op, path: op.path })), expectedRevision });
    const call = this.mutateCalls.filter((entry) => entry.ns === ns).length;
    const plan = this.mutatePlan.get(ns);
    if (plan !== undefined && plan[call - 1] !== undefined) throw plan[call - 1];
    if (expectedRevision !== undefined && (this.revision.get(ns) ?? 0) !== expectedRevision) throw CONFLICT;
    const section = this.user.get(ns) ?? {};
    for (const op of ops) {
      if (op.op === 'set') {
        deepDelete(section, op.path);
        let node: unknown = section;
        for (const key of op.path.slice(0, -1)) {
          if (node === null || typeof node !== 'object') break;
          node = (node as Json)[key] ?? ((node as Json)[key] = {});
        }
        if (node !== null && typeof node === 'object') (node as Json)[op.path[op.path.length - 1]!] = op.value;
      } else {
        deepDelete(section, op.path);
      }
    }
    this.user.set(ns, section);
    this.revision.set(ns, (this.revision.get(ns) ?? 0) + 1);
  }
}

function recordingLogger(): Logger & { lines: string[] } {
  const lines: string[] = [];
  const push = (message: string) => lines.push(message);
  return { lines, info: push, warn: push, error: push, debug: push } as never;
}

function makeEnabler(settings: FakeSettings = new FakeSettings()): {
  settings: FakeSettings;
  logger: Logger & { lines: string[] };
  enabler: LoginProfileEnabler;
  input: LoginAutoEnableInput;
} {
  settings.revision.set('llm-pi-ai', 3);
  settings.user.set('llm-pi-ai', { providers: {} });
  settings.revision.set('dsh-build', 7);
  const logger = recordingLogger();
  const enabler = new LoginProfileEnabler({ settings, logger });
  const input: LoginAutoEnableInput = {
    flowKey: FLOW_KEY,
    catalogId: CATALOG_ID,
    baselineConfigured: false,
    nowConfigured: true,
  };
  return { settings, logger, enabler, input };
}


type Listener = (...args: unknown[]) => void;

interface BridgeWorld {
  run: ((interaction: LoginInteraction, key: string) => Promise<void>) | null;
  writeRecord(key: string): void;
  fire(event: string, ...args: unknown[]): void;
  settings: FakeSettings;
  enablerCalls: LoginAutoEnableInput[];
  events: Array<Record<string, unknown> & { phase?: string }>;
  bridge: LoginBridge;
  waitForPrompting(): Promise<void>;
  waitForClosed(): Promise<void>;
  settle(): Promise<void>;
}

function makeBridgeWorld(): BridgeWorld {
  const listeners = new Map<string, Listener[]>();
  const fire = (event: string, ...args: unknown[]): void => {
    for (const listener of listeners.get(event) ?? []) listener(...args);
  };
  const records = new Set<string>();
  const settings = new FakeSettings();
  settings.revision.set('llm-pi-ai', 3);
  settings.revision.set('dsh-build', 7);
  const logger = recordingLogger();
  const enablerCalls: LoginAutoEnableInput[] = [];
  const events: Array<Record<string, unknown> & { phase?: string }> = [];
  const worldRef: { world: BridgeWorld | null } = { world: null };
  const auth = {
    beginCalls: [] as LoginBeginRequest[],
    cancelCalls: [] as string[],
    inFlight: new Set<string>(),
    async begin(request: LoginBeginRequest) {
      auth.beginCalls.push(request);
      auth.inFlight.add(request.key);
      let status: 'authorized' | 'cancelled' = 'authorized';
      try {
        if (worldRef.world!.run !== null) await worldRef.world!.run(request.interaction, request.key);
      } catch (error) {
        if (error instanceof AuthorizationDeclinedError) status = 'cancelled';
        else {
          auth.inFlight.delete(request.key);
          fire('authorization/settled', request.key, 'failed');
          throw error;
        }
      }
      auth.inFlight.delete(request.key);
      fire('authorization/settled', request.key, status);
      return { status };
    },
    cancel(key: string) {
      auth.cancelCalls.push(key);
    },
    list() {
      return [];
    },
  };
  const bridge = new LoginBridge(
    {
      pushControl: (event) => events.push(event.payload as never),
      pushResult: () => {},
      resolveRow: (id) => loginRowFromRowId(id) ?? undefined,
      authorization: auth,
      credentials: { describeRecord: async (key: string) => ({ configured: records.has(key) }) },
      // 生产接线镜像（lifecycle.loginBegin）：settings 在场 → 构造真 enabler。
      autoEnable: {
        run: async (input) => {
          enablerCalls.push(input);
          return new LoginProfileEnabler({ settings, logger }).run(input);
        },
      },
      logger,
      onSettled: (listener) => {
        listeners.set('authorization/settled', [listener as Listener]);
        return () => {};
      },
      onRecordUpdated: (listener) => {
        listeners.set('credentials/record-updated', [listener as Listener]);
        return () => {};
      },
      settledWaitMs: 30,
    },
    5,
  );
  const world: BridgeWorld = {
    run: null,
    writeRecord(key: string): void {
      records.add(key);
      fire('credentials/record-updated', key);
    },
    fire,
    settings,
    enablerCalls,
    events,
    bridge,
    async waitForPrompting(): Promise<void> {
      const start = Date.now();
      while (!events.some((frame) => frame.phase === 'prompting')) {
        if (Date.now() - start > 1000) throw new Error('waitForPrompting: no prompting frame');
        await new Promise((resolve) => setTimeout(resolve, 5));
      }
    },
    async waitForClosed(): Promise<void> {
      const start = Date.now();
      while (!events.some((frame) => frame.phase === 'closed')) {
        if (Date.now() - start > 1000) throw new Error('waitForClosed: no closed frame');
        await new Promise((resolve) => setTimeout(resolve, 5));
      }
    },
    async settle(): Promise<void> {
      await new Promise((resolve) => setTimeout(resolve, 0));
    },
  };
  worldRef.world = world;
  return world;
}

test('门槛①：外来的 authorized settled（非本次发起）不触发任何写入；本次发起的才写', async () => {
  const world = makeBridgeWorld();
  // flow：一次 secret prompt（answer 后提交 record → authorized 结算）。
  world.run = async (interaction, key) => {
    const answer = await interaction.prompt({ kind: 'secret', message: 'Enter OpenRouter API key' });
    world.writeRecord(key);
  };
  await world.bridge.begin(FLOW_ROW_ID);
  await world.waitForPrompting();
  // 别人的 settled（同 key、authorized）——`authorization/settled` 只带 key
  // 无尝试身份；桥只认自己 begin() 的 resolve。
  world.fire('authorization/settled', FLOW_KEY, 'authorized');
  await world.settle();
  assert.equal(world.enablerCalls.length, 0, '外来 settled 零调用');
  assert.equal(world.settings.updateCalls.length, 0, '零写入');
  // 现在「本次」结算：答 prompt → flow 提交 record（宿主事件先到）→ authorized。
  world.bridge.answer('sk-or-test-value');
  await world.waitForClosed();
  await world.settle();
  assert.equal(world.enablerCalls.length, 1, '本次发起的 authorized 恰好一次调用');
  assert.deepEqual(
    world.settings.updateCalls.map((call) => call.ns),
    ['llm-pi-ai', 'dsh-build'],
    '两笔写入发生',
  );
});

test('门槛②反例：尝试前 record 已存在 → 不写、文案维持「该凭据已写入」（事件不再是例外，W9 收窄）', async () => {
  const { settings, enabler, input } = makeEnabler();
  const outcome = await enabler.run({ ...input, baselineConfigured: true });
  assert.equal(outcome.enabled, false);
  assert.equal(outcome.message, t('login.settled.authorized'), '不声称「已为你启用该路由」');
  assert.equal(outcome.tone, 'success');
  assert.equal(settings.updateCalls.length, 0, '零写入');
});

test('门槛②fail-closed（L4 R6）：基线读失败（undefined）→ 零写入、如实呈现「无法确认此前状态」', async () => {
  const { settings, enabler, input } = makeEnabler();
  const outcome = await enabler.run({ ...input, baselineConfigured: undefined });
  assert.equal(outcome.enabled, false);
  assert.equal(outcome.tone, 'neutral', '读不到不是错误也不是全成：中性、如实');
  assert.equal(outcome.message, t('login.autoenable.baseline_unknown'));
  assert.notEqual(outcome.message, t('login.settled.authorized'), '不得维持「该凭据已写入」的默认全成语');
  assert.notEqual(outcome.message, t('login.autoenable.all_ok'));
  assert.equal(settings.updateCalls.length, 0, 'fail-closed：零写入');
  assert.equal(settings.mutateCalls.length, 0);
});

test('门槛②收尾：authorized 后现读 record 不在场（①失败）→ 零写入', async () => {
  const { settings, enabler, input } = makeEnabler();
  const outcome = await enabler.run({ ...input, nowConfigured: false });
  assert.equal(outcome.enabled, false);
  assert.equal(settings.updateCalls.length, 0, '零写入');
  assert.equal(settings.mutateCalls.length, 0);
});

test('门槛③反例：写前重读 profile 已存在（用户手写）→ 不写、用户 profile 逐字不变', async () => {
  const { settings, enabler, input } = makeEnabler();
  const userWritten = { displayName: '用户手写', compat: { reasoning: false } };
  settings.user.set('llm-pi-ai', { providers: { openrouter: userWritten } });
  const outcome = await enabler.run(input);
  assert.equal(outcome.enabled, false);
  assert.equal(outcome.message, t('login.settled.authorized'));
  assert.equal(settings.updateCalls.length, 0, '零写入（绝不改写用户已有 profile）');
  assert.deepEqual(
    (settings.user.get('llm-pi-ai')!.providers as Json).openrouter,
    userWritten,
    '用户手写 profile 逐字不变',
  );
});


test('撤销：unset 恰好删该 provider 的 profile 键与标记，用户其它字段逐字保留', async () => {
  const { settings, enabler } = makeEnabler();
  // 既有地面：用户手写 demo profile + 我们自动启用过的 openrouter + 用户语言设置。
  settings.user.set('llm-pi-ai', {
    providers: { demo: { displayName: '我的 Demo' }, openrouter: {} },
  });
  settings.user.set('dsh-build', {
    language: 'zh',
    login: { autoProfiles: { openrouter: true } },
  });
  const outcome = await enabler.revoke(CATALOG_ID);
  assert.equal(outcome.profileRemoved, true);
  assert.equal(outcome.markerRemoved, true);
  assert.equal(outcome.tone, 'success');
  assert.equal(outcome.message, t('login.autoenable.revoked'));
  // 恰好两笔 unset，路径逐段核对。
  assert.deepEqual(
    settings.mutateCalls.map((call) => ({ ns: call.ns, ops: call.ops })),
    [
      { ns: 'llm-pi-ai', ops: [{ op: 'unset', path: ['providers', 'openrouter'] }] },
      { ns: 'dsh-build', ops: [{ op: 'unset', path: ['login', 'autoProfiles', 'openrouter'] }] },
    ],
  );
  // 我们写的两处都清了。
  const providers = settings.user.get('llm-pi-ai')!.providers as Json;
  assert.equal(providers.openrouter, undefined, '我们写的 profile 键已删');
  assert.deepEqual(providers.demo, { displayName: '我的 Demo' }, '用户手写 profile 不被波及');
  const dshBuild = settings.user.get('dsh-build')!;
  assert.equal((dshBuild.login as Json)?.autoProfiles && ((dshBuild.login as Json).autoProfiles as Json).openrouter, undefined, '标记已清');
  assert.equal(dshBuild.language, 'zh', '用户自己的设置不被波及');
});

test('撤销半成功（标记清除失败）：如实报「配置已移除、记录未清」，不报完全成功/失败', async () => {
  const { settings, enabler } = makeEnabler();
  settings.user.set('llm-pi-ai', { providers: { openrouter: {} } });
  settings.user.set('dsh-build', { login: { autoProfiles: { openrouter: true } } });
  settings.mutatePlan.set('dsh-build', [CONFLICT, CONFLICT]);
  const outcome = await enabler.revoke(CATALOG_ID);
  assert.equal(outcome.profileRemoved, true);
  assert.equal(outcome.markerRemoved, false);
  assert.equal(outcome.tone, 'neutral');
  assert.equal(outcome.message, t('login.autoenable.revoke_marker_failed'), '键名按「哪笔没成」取');
  assert.notEqual(outcome.message, t('login.autoenable.revoked'));
  const dshCalls = settings.mutateCalls.filter((call) => call.ns === 'dsh-build');
  assert.equal(dshCalls.length, 2, 'SETTINGS_CONFLICT 重放恰好一次');
});


test('矩阵①失败（authorized 却未能确认 record）：error 色、零写入、措辞只陈述未确证', async () => {
  const { settings, enabler, input } = makeEnabler();
  const outcome = await enabler.run({ ...input, nowConfigured: undefined });
  assert.equal(outcome.tone, 'error');
  assert.equal(outcome.message, t('login.autoenable.record_unconfirmed'));
  // 与「完全成功」「完全失败（登录尝试失败）」的措辞都不同格。
  assert.notEqual(outcome.message, t('login.autoenable.all_ok'));
  assert.notEqual(outcome.message, t('login.settled.failed'));
  assert.equal(settings.updateCalls.length, 0, '恢复动作：什么都不写');
});

test('矩阵①成②败：凭据已写入的事实被陈述（非完全失败），启用未发生（非完全成功）', async () => {
  const { settings, enabler, input } = makeEnabler();
  settings.updatePlan.set('llm-pi-ai', [new Error('probe: not configurable')]);
  const outcome = await enabler.run(input);
  assert.equal(outcome.message, t('login.autoenable.profile_failed'));
  assert.ok(outcome.message.includes('已写入'), '文案陈述①已落笔（不报完全失败）');
  assert.ok(outcome.message.includes('未成功') || outcome.message.includes('未'), '文案陈述②未落笔（不报完全成功）');
  assert.notEqual(outcome.message, t('login.autoenable.all_ok'));
  assert.notEqual(outcome.message, t('login.settled.failed'));
  assert.equal(settings.updateCalls.filter((call) => call.ns === 'dsh-build').length, 0, '恢复动作：不落假账');
});

test('矩阵②成③败：已启用的事实被陈述（非完全失败），记录未落笔被陈述（非完全成功），不回滚', async () => {
  const { settings, enabler, input } = makeEnabler();
  settings.updatePlan.set('dsh-build', [CONFLICT, CONFLICT]);
  const outcome = await enabler.run(input);
  assert.equal(outcome.message, t('login.autoenable.marker_failed'));
  assert.ok(outcome.message.includes('已启用'), '文案陈述②已落笔');
  assert.ok(outcome.message.includes('失败'), '文案陈述③未落笔');
  assert.notEqual(outcome.message, t('login.autoenable.all_ok'));
  assert.notEqual(outcome.message, t('login.settled.failed'));
  assert.deepEqual((settings.user.get('llm-pi-ai')!.providers as Json).openrouter, {}, '恢复动作：不回滚已写的 profile');
});

test('矩阵全成：唯一允许的成功文案「该凭据已写入，已为你启用该路由」（无「你已登录」）', async () => {
  const { enabler, input } = makeEnabler();
  const outcome = await enabler.run(input);
  assert.equal(outcome.tone, 'success');
  assert.equal(outcome.message, t('login.autoenable.all_ok'));
  assert.ok(!outcome.message.includes('你已登录'), '不说「你已登录」');
});

test('四个矩阵格的文案两两互异（每格可辨识）', async () => {
  const { settings, enabler, input } = makeEnabler();
  const allOk = (await enabler.run(input)).message;
  settings.updatePlan.set('llm-pi-ai', [CONFLICT, CONFLICT]);
  const profileFailed = (await enabler.run(input)).message;
  const recordUnconfirmed = (await enabler.run({ ...input, nowConfigured: undefined })).message;
  const fresh = makeEnabler();
  fresh.settings.updatePlan.set('dsh-build', [CONFLICT, CONFLICT]);
  const markerFailed = (await fresh.enabler.run(fresh.input)).message;
  const distinct = new Set([allOk, profileFailed, recordUnconfirmed, markerFailed]);
  assert.equal(distinct.size, 4, '四格文案逐格可辨识');
});


test('W19 revoke：login 自写兄弟字段在场 → 写前拒绝、零回收、如实点名', async () => {
  const { settings, enabler } = makeEnabler();
  settings.user.set('llm-pi-ai', { providers: { openrouter: {} } });
  const userLogin = { autoProfiles: { openrouter: true }, customUserNote: 'KEEP USER TEXT' };
  settings.user.set('dsh-build', { language: 'zh', login: userLogin });
  const outcome = await enabler.revoke(CATALOG_ID);
  assert.equal(outcome.profileRemoved, false);
  assert.equal(outcome.markerRemoved, false);
  assert.equal(outcome.tone, 'neutral');
  assert.ok(outcome.message.includes('customUserNote'));
  assert.deepEqual(settings.mutateCalls, [], 'do not reach the host volatile projection');
  assert.deepEqual(settings.user.get('dsh-build')!.login, userLogin);
  assert.deepEqual(settings.user.get('llm-pi-ai')!.providers, { openrouter: {} });
});
