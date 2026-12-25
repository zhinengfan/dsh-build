/**
 * （静默漂移，合同）：登录列表里
 * `signed-in-not-enabled` 行（record 在、该 provider 的 profile 缺）的
 * `Enter` 只补写最小 profile `{}` + 归属标记，**不重新登录**：
 *
 * - 零 `authorization.begin`、零 prompt（修复前：lifecycle 直接新建桥走
 *   begin —— 该行实际会重新授权，且重新授权后基线 configured=true 又触发
 *   零启用分支，「未启用」故障无法恢复）；
 * - 行资格在**选中时现算**（现读 record configured + profile 缺失），不认
 *   列表快照、不从 rowId 猜：profile 在选中后已存在 → 零写入并如实呈现；
 * - 其它行形态不变：未登录 / 读失败 → 照旧走 begin 路径；
 * 补写受门槛③ + 三态取证约束（login-profile.ts 的 enableOnly）。
 *
 * 桥级测试构造 LoginBridge（先例 tests/login-autoenable.test.ts），
 * autoEnable 注入真实 LoginProfileEnabler（镜像生产接线 lifecycle.loginBegin：
 * settings 在场才构造）。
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
const ACCOUNT_ROW_ID = loginRowId({
  provider: 'deepseek',
  source: 'deepseek-account-platform',
  refOrKey: 'default',
  method: 'browser',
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

class FakeSettings implements LoginProfileSettingsSeam {
  revision = new Map<string, number>();
  user = new Map<string, Json>();
  updatePlan = new Map<string, unknown[]>();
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
    throw new Error('本套件不涉及 mutate 路径');
  }
}

function recordingLogger(): Logger & { lines: string[] } {
  const lines: string[] = [];
  const push = (message: string) => lines.push(message);
  return { lines, info: push, warn: push, error: push, debug: push } as never;
}

interface BridgeWorld {
  run: ((interaction: LoginInteraction, key: string) => Promise<void>) | null;
  writeRecord(key: string): void;
  settings: FakeSettings;
  enablerCalls: (LoginAutoEnableInput & { via: string })[];
  events: Array<Record<string, unknown> & { phase?: string }>;
  results: Array<{ text: string; outcome?: string }>;
  authBeginCalls: LoginBeginRequest[];
  bridge: LoginBridge;
  waitForClosed(): Promise<void>;
  settle(): Promise<void>;
}

function makeBridgeWorld(options: { records?: string[]; providers?: Json } = {}): BridgeWorld {
  const records = new Set<string>(options.records ?? []);
  const settings = new FakeSettings();
  settings.revision.set('llm-pi-ai', 3);
  settings.user.set('llm-pi-ai', { providers: options.providers ?? { demo: { displayName: '我的 Demo' } } });
  settings.revision.set('dsh-build', 7);
  settings.user.set('dsh-build', { language: 'zh' });
  const logger = recordingLogger();
  const enablerCalls: (LoginAutoEnableInput & { via: string })[] = [];
  const events: Array<Record<string, unknown> & { phase?: string }> = [];
  const results: Array<{ text: string; outcome?: string }> = [];
  const worldRef: { world: BridgeWorld | null } = { world: null };
  const auth = {
    beginCalls: [] as LoginBeginRequest[],
    async begin(request: LoginBeginRequest) {
      auth.beginCalls.push(request);
      let status: 'authorized' | 'cancelled' = 'authorized';
      try {
        if (worldRef.world!.run !== null) await worldRef.world!.run(request.interaction, request.key);
      } catch (error) {
        if (error instanceof AuthorizationDeclinedError) status = 'cancelled';
        else throw error;
      }
      return { status };
    },
    cancel() {},
    list() {
      return [];
    },
  } as unknown as LoginBeginAuthorizationSeam & { beginCalls: LoginBeginRequest[] };
  const bridge = new LoginBridge(
    {
      pushControl: (event) => events.push(event.payload as never),
      pushResult: (text, outcome) => results.push({ text, ...(outcome === undefined ? {} : { outcome }) }),
      resolveRow: (id) => loginRowFromRowId(id) ?? undefined,
      authorization: auth,
      credentials: { describeRecord: async (key: string) => ({ configured: records.has(key) }) },
      // 生产接线镜像（lifecycle.loginBegin）：settings 在场 → 构造真 enabler；
      // spy 记录走的是 run（登录附随）还是 enableOnly（只启用补写）。
      autoEnable: {
        run: async (input: LoginAutoEnableInput) => {
          enablerCalls.push({ ...input, via: 'run' });
          return new LoginProfileEnabler({ settings, logger }).run(input);
        },
        enableOnly: async (catalogId: string) => {
          enablerCalls.push({
            flowKey: FLOW_KEY,
            catalogId,
            baselineConfigured: records.has(FLOW_KEY),
            nowConfigured: records.has(FLOW_KEY),
            via: 'enableOnly',
          });
          return new LoginProfileEnabler({ settings, logger }).enableOnly(catalogId);
        },
      },
      settings,
      logger,
      onSettled: () => () => {},
      onRecordUpdated: () => () => {},
      settledWaitMs: 30,
    },
    5,
  );
  const world: BridgeWorld = {
    run: null,
    writeRecord(key: string): void {
      records.add(key);
    },
    settings,
    enablerCalls,
    events,
    results,
    authBeginCalls: auth.beginCalls,
    bridge,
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

function settledOf(world: BridgeWorld): { outcome: string; message: string; tone: string } {
  const closed = world.events.find((frame) => frame.phase === 'closed');
  assert.ok(closed !== undefined, '应有 closed 结算帧');
  return (closed.settled as { outcome: string; message: string; tone: string });
}


test('S1：signed-in-not-enabled 行 Enter → 只写 {} + marker，零 begin、零 prompt', async () => {
  const world = makeBridgeWorld({ records: [FLOW_KEY] });
  assert.equal(world.bridge.begin(FLOW_ROW_ID), 'started');
  await world.waitForClosed();
  await world.settle();
  // 零重新登录：seam begin 一次都不发（修复前该行会走 begin 重新授权）。
  assert.equal(world.authBeginCalls.length, 0, '零 authorization.begin');
  assert.equal(world.events.some((frame) => frame.phase === 'prompting'), false, '零 prompt');
  // 只补写两笔：最小 profile {} + 归属标记（补写经 enableOnly，不是 run）。
  assert.deepEqual(
    world.settings.updateCalls.map((call) => call.ns),
    ['llm-pi-ai', 'dsh-build'],
    '恰好两笔写入',
  );
  assert.deepEqual(world.settings.updateCalls[0]!.patch, { providers: { openrouter: {} } }, 'profile 恰为 {}');
  assert.deepEqual(world.settings.updateCalls[1]!.patch, { login: { autoProfiles: { openrouter: true } } }, '归属标记落笔');
  assert.equal(world.enablerCalls.length, 1);
  assert.equal(world.enablerCalls[0]!.via, 'enableOnly', '走只启用臂，不走登录附随 run');
  // 呈现：成功且点明「未重新登录」，不说「该凭据已写入」。
  const settled = settledOf(world);
  assert.equal(settled.outcome, 'authorized');
  assert.equal(settled.tone, 'success');
  assert.equal(settled.message, t('login.enableonly.done'));
  assert.notEqual(settled.message, t('login.settled.authorized'));
  assert.equal(world.results.at(-1)!.outcome, 'success');
});

test('S1：选中时 profile 已存在（列表快照过期）→ 零写入、零 begin，如实呈现「已启用」', async () => {
  const world = makeBridgeWorld({ records: [FLOW_KEY], providers: { openrouter: { displayName: '用户手写' } } });
  assert.equal(world.bridge.begin(FLOW_ROW_ID), 'started');
  await world.waitForClosed();
  await world.settle();
  assert.equal(world.authBeginCalls.length, 0, '零 authorization.begin');
  assert.equal(world.settings.updateCalls.length, 0, '零写入（绝不改写用户已有 profile）');
  assert.deepEqual((world.settings.user.get('llm-pi-ai')!.providers as Json).openrouter, { displayName: '用户手写' });
  const settled = settledOf(world);
  assert.equal(settled.outcome, 'failed');
  assert.equal(settled.tone, 'neutral');
  assert.equal(settled.message, t('login.enableonly.exists'));
  assert.notEqual(settled.message, t('login.autoenable.all_ok'));
});


test('S1 对照：未登录行（signed-out）Enter 仍走 begin 路径', async () => {
  const world = makeBridgeWorld({ records: [] });
  assert.equal(world.bridge.begin(FLOW_ROW_ID), 'started');
  await world.waitForClosed();
  await world.settle();
  assert.equal(world.authBeginCalls.length, 1, '照旧发起 seam begin');
  assert.equal(world.enablerCalls.filter((call) => call.via === 'enableOnly').length, 0, '不走只启用臂');
  assert.equal(world.settings.updateCalls.length, 0, 'record 未能确认 → 零写入（既有门槛②语义不变）');
});

test('S1 对照：选中时 settings 读失败（profile 状态不可确认）→ 不进只启用臂，照旧走 begin', async () => {
  const world = makeBridgeWorld({ records: [FLOW_KEY] });
  world.settings.describe = () => {
    throw new Error('probe: settings unreadable at selection');
  };
  assert.equal(world.bridge.begin(FLOW_ROW_ID), 'started');
  await world.waitForClosed();
  await world.settle();
  assert.equal(world.authBeginCalls.length, 1, '状态不可确认 ≠ 未启用：保守走 begin（不写 settings）');
  assert.equal(world.settings.updateCalls.length, 0, '零 settings 写入');
});

test('S1 对照：账号行 Enter 不进只启用臂（账号行不进三态）', async () => {
  const world = makeBridgeWorld({ records: ['deepseek-account-platform/default'] });
  assert.equal(world.bridge.begin(ACCOUNT_ROW_ID), 'started');
  await world.waitForClosed();
  await world.settle();
  assert.equal(world.authBeginCalls.length, 1, '账号行照旧走 begin');
  assert.equal(world.enablerCalls.length, 0, '零自动启用/只启用调用');
  assert.equal(world.settings.updateCalls.length, 0, '零 settings 写入');
});


test('S1 半成功：marker 写入失败 → profile 已补写、如实告知（不报完全成功）', async () => {
  const world = makeBridgeWorld({ records: [FLOW_KEY] });
  world.settings.updatePlan.set('dsh-build', [CONFLICT, CONFLICT]);
  assert.equal(world.bridge.begin(FLOW_ROW_ID), 'started');
  await world.waitForClosed();
  await world.settle();
  assert.equal(world.authBeginCalls.length, 0, '零 authorization.begin');
  assert.deepEqual((world.settings.user.get('llm-pi-ai')!.providers as Json).openrouter, {}, 'profile 已补写且不回滚');
  const settled = settledOf(world);
  assert.equal(settled.outcome, 'authorized');
  assert.equal(settled.tone, 'neutral');
  assert.equal(settled.message, t('login.enableonly.marker_failed'));
  assert.notEqual(settled.message, t('login.enableonly.done'));
});

test('S1 三态：补写冲突重放窗口里 profile 被并行写者创建 → 零提交、不认领', async () => {
  const world = makeBridgeWorld({ records: [FLOW_KEY] });
  world.settings.updatePlan.set('llm-pi-ai', [CONFLICT]);
  const rawUpdate = world.settings.update.bind(world.settings);
  world.settings.update = async (ns, patch, expectedRevision) => {
    if (ns === 'llm-pi-ai' && world.settings.updateCalls.filter((call) => call.ns === 'llm-pi-ai').length === 0) {
      // 并行写者：revision 推走（制造冲突）并手写同 id profile。
      world.settings.revision.set('llm-pi-ai', 9);
      world.settings.user.set('llm-pi-ai', { providers: { openrouter: { displayName: '用户手写' } } });
    }
    await rawUpdate(ns, patch, expectedRevision);
  };
  assert.equal(world.bridge.begin(FLOW_ROW_ID), 'started');
  await world.waitForClosed();
  await world.settle();
  assert.equal(world.authBeginCalls.length, 0, '零 authorization.begin');
  const piAiCalls = world.settings.updateCalls.filter((call) => call.ns === 'llm-pi-ai');
  assert.equal(piAiCalls.length, 1, '门槛③复检拦截：零重放');
  assert.equal(world.settings.updateCalls.filter((call) => call.ns === 'dsh-build').length, 0, '零 marker');
  assert.deepEqual((world.settings.user.get('llm-pi-ai')!.providers as Json).openrouter, { displayName: '用户手写' });
  const settled = settledOf(world);
  assert.equal(settled.message, t('login.enableonly.exists'), '按「已是启用状态」如实呈现，不认领用户的 profile');
});
