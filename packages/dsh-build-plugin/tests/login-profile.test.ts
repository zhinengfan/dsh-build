/**
 * 三笔写入（8 的 TS 切片）：
 *
 * - 全成：`llm-pi-ai.providers.<id>` **只多 `{}` 这一个键**且用户已有字段
 *   逐字不变；`dsh-build.login.autoProfiles.<id>` 落笔；`describe()` 生效值
 *   断言；成功文案「该凭据已写入，已为你启用该路由」（不说「你已登录」）。
 * - `SETTINGS_CONFLICT` 重读重放**恰好一次**（第一次抛冲突、第二次成功的
 *   假 settings 断言调用次数与重读后的 revision）。
 * - 半成功格（①成②败 / ②成③败）：逐格文案与恢复动作（不落假账标记 /
 *   不回滚 profile），绝不报成完全成功或完全失败。
 * 账号臂零 TUI 写入（8 的适用范围半边）：账号行 authorized 不进
 *   自动启用模块——零 settings 调用、文案维持「该凭据已写入」。
 *
 * 假 settings 按宿主实测语义搭（dsh-settings lib）：`update` 深合并
 * （`{}` 对已有值是零键 no-op）、`describe()` 的 `value` 是合并后生效值、
 * `revision` 是 SETTINGS_CONFLICT 判据、mutate 的 unset 路径 op 恰好删键。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Logger } from '@deepseek-ai/cordis';
import { AuthorizationDeclinedError } from '@deepseek-ai/dsh-authorization';

import { setUiLocale, t } from '../src/i18n.js';
import { buildLoginListingEvent, loginRowFromRowId, loginRowId } from '../src/login.js';
import { LoginBridge } from '../src/login-bridge.js';
import type { LoginBeginAuthorizationSeam, LoginBeginRequest, LoginInteraction } from '../src/login-bridge.js';
import { buildLogoutListingEvent } from '../src/login-logout.js';
import { LoginProfileEnabler } from '../src/login-profile.js';
import type { LoginProfileSettingsSeam } from '../src/login-profile.js';

setUiLocale('zh');

const FLOW_KEY = 'llm-pi-ai/openrouter';
const CATALOG_ID = 'openrouter';


const CONFLICT = Object.assign(new Error('probe: settings changed elsewhere'), { code: 'SETTINGS_CONFLICT' });

type Json = Record<string, unknown>;

function deepClone(value: Json): Json {
  return JSON.parse(JSON.stringify(value)) as Json;
}

/** 宿主 mergeLayers 语义：普通对象递归合并，其余（数组/标量/null）整值覆盖，undefined 跳过。 */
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

interface UpdateCall {
  ns: string;
  patch: Json;
  expectedRevision: number | undefined;
}
interface MutateCall {
  ns: string;
  ops: { op: string; path: readonly string[] }[];
  expectedRevision: number | undefined;
}

/** 形状与语义照宿主 dsh-settings：user 层 + 生效值（base ∪ user）+ revision 守卫 + 故障计划。 */
class FakeSettings implements LoginProfileSettingsSeam {
  revision = new Map<string, number>();
  user = new Map<string, Json>();
  base = new Map<string, Json>();
  /** ns → 逐次 update 抛的错误（耗尽后成功）；配 onUpdate 可先模拟并行写再抛冲突。 */
  updatePlan = new Map<string, unknown[]>();
  mutatePlan = new Map<string, unknown[]>();
  /** 每次 update 前 触发（call 从 1 起）——模拟并行写者（revision++ 后抛冲突）。 */
  onUpdate: ((ns: string, call: number) => void) | null = null;
  updateCalls: UpdateCall[] = [];
  mutateCalls: MutateCall[] = [];

  describe() {
    const namespaces = new Set<string>([...this.revision.keys(), ...this.user.keys(), ...this.base.keys()]);
    return [...namespaces].map((ns) => ({
      ns,
      value: deepMerge(deepClone(this.base.get(ns) ?? {}), this.user.get(ns) ?? {}),
      user: deepClone(this.user.get(ns) ?? {}),
      revision: this.revision.get(ns) ?? 0,
    }));
  }

  async update(ns: string, patch: object, expectedRevision?: number): Promise<void> {
    this.updateCalls.push({ ns, patch: deepClone(patch as Json), expectedRevision });
    const call = this.updateCalls.filter((entry) => entry.ns === ns).length;
    this.onUpdate?.(ns, call);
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
        const parent = op.path.length > 1 ? deepGet(section, op.path.slice(0, -1)) : section;
        if (parent !== null && typeof parent === 'object') {
          (parent as Json)[op.path[op.path.length - 1]!] = op.value;
        }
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

/** 用户的既有面（测试断言「逐字不变」的基准；每个测试现场深拷贝）。 */
const USER_PI_AI_PROVIDERS: Json = {
  demo: { displayName: '我的 Demo', defaultContextWindow: 999, compat: { reasoning: true } },
};
const USER_DSH_BUILD: Json = { language: 'zh', display: { preset: 'verbose' } };

function makeEnabler(): {
  settings: FakeSettings;
  logger: Logger & { lines: string[] };
  enabler: LoginProfileEnabler;
  input: Parameters<LoginProfileEnabler['run']>[0];
} {
  const settings = new FakeSettings();
  settings.revision.set('llm-pi-ai', 3);
  settings.user.set('llm-pi-ai', { providers: deepClone(USER_PI_AI_PROVIDERS) });
  settings.base.set('llm-pi-ai', { providers: { demo: { models: { default: 'demo-3.0-flash' } } } });
  settings.revision.set('dsh-build', 7);
  settings.user.set('dsh-build', deepClone(USER_DSH_BUILD));
  const logger = recordingLogger();
  const enabler = new LoginProfileEnabler({ settings, logger });
  const input = {
    flowKey: FLOW_KEY,
    catalogId: CATALOG_ID,
    baselineConfigured: false,
    nowConfigured: true,
  };
  return { settings, logger, enabler, input };
}


test('全成：profile 只多 {} 一个键、用户已有字段逐字不变、标记落笔、describe() 生效值跟随', async () => {
  const { settings, enabler, input } = makeEnabler();
  const outcome = await enabler.run(input);
  assert.equal(outcome.enabled, true);
  assert.equal(outcome.tone, 'success');
  assert.equal(outcome.message, t('login.autoenable.all_ok'));
  assert.ok(!outcome.message.includes('登录'), '成功文案不得出现「登录」');
  // 恰好两笔写入，patch 逐字段核对。
  assert.deepEqual(
    settings.updateCalls.map((call) => call.ns),
    ['llm-pi-ai', 'dsh-build'],
  );
  assert.deepEqual(settings.updateCalls[0]!.patch, { providers: { openrouter: {} } }, 'profile patch 只有 {} 这一个键');
  assert.equal(settings.updateCalls[0]!.expectedRevision, 3, '带 describe 读到的 revision');
  assert.deepEqual(settings.updateCalls[1]!.patch, { login: { autoProfiles: { openrouter: true } } }, '归属标记落笔');
  assert.equal(settings.updateCalls[1]!.expectedRevision, 7);
  // 用户已有字段逐字不变（含同 ns 的其它段与其它 provider）。
  const piAiUser = settings.user.get('llm-pi-ai')!;
  assert.deepEqual((piAiUser.providers as Json).demo, USER_PI_AI_PROVIDERS.demo, '用户已有 profile 逐字不变');
  assert.deepEqual(Object.keys(piAiUser.providers as Json).sort(), ['demo', 'openrouter'], '只多出 openrouter 一键');
  assert.deepEqual((piAiUser.providers as Json).openrouter, {}, '新键恰为 {}');
  const dshBuildUser = settings.user.get('dsh-build')!;
  assert.equal(dshBuildUser.language, 'zh', '用户自己的 dsh-build 设置不被波及');
  assert.deepEqual(dshBuildUser.display, { preset: 'verbose' });
  assert.deepEqual(dshBuildUser.login, { autoProfiles: { openrouter: true } });
  // describe() 生效值断言（value = base ∪ user 合并后的实况）。
  const descriptor = settings.describe().find((entry) => entry.ns === 'llm-pi-ai')!;
  const providers = (descriptor.value as Json).providers as Json;
  assert.deepEqual(providers.openrouter, {});
  assert.equal(descriptor.revision, 4, '写入后 revision 前进一格');
});

test('冲突窗口里 profile 被并行写者创建：重放前写前重读拦下——零写入、不落标记、并行内容原样', async () => {
  const { settings, enabler, input } = makeEnabler();
  settings.updatePlan.set('llm-pi-ai', [CONFLICT]);
  settings.onUpdate = (ns, call) => {
    if (ns === 'llm-pi-ai' && call === 1) {
      // 并行写者：revision 推走（制造冲突）且恰好手写了同 id 的 profile。
      settings.revision.set('llm-pi-ai', 9);
      settings.user.set('llm-pi-ai', {
        providers: { ...deepClone(USER_PI_AI_PROVIDERS), openrouter: { displayName: '用户手写' } },
      });
    }
  };
  const outcome = await enabler.run(input);
  assert.equal(outcome.enabled, false);
  assert.equal(outcome.message, t('login.settled.authorized'), 'profile 不是我们写的 → 不落标记、不声称启用');
  const piAiCalls = settings.updateCalls.filter((call) => call.ns === 'llm-pi-ai');
  assert.equal(piAiCalls.length, 1, '重放未发生（门槛③写前重读拦截）');
  assert.equal(settings.updateCalls.filter((call) => call.ns === 'dsh-build').length, 0, '绝不给用户手写 profile 落我们的标记');
  assert.deepEqual(
    (settings.user.get('llm-pi-ai')!.providers as Json).openrouter,
    { displayName: '用户手写' },
    '并行写者的内容一字不动',
  );
});

test('S3 反例（L11 审计）：重放取证 describe 抛错 → 零 profile 提交、零 marker、不认领用户的 {}', async () => {
  const { settings, enabler, input } = makeEnabler();
  // 外部写者：初次 update 冲突的同一刻，手写同 id 的**空** profile {} 并推进
  // revision；此后 describe 一直抛错（重放取证窗口读失败——读失败 ≠ profile
  // 不存在， / 同判据）。
  let externalWriteHappened = false;
  settings.updatePlan.set('llm-pi-ai', [CONFLICT]);
  settings.onUpdate = (ns, call) => {
    if (ns === 'llm-pi-ai' && call === 1) {
      externalWriteHappened = true;
      settings.revision.set('llm-pi-ai', 9);
      settings.user.set('llm-pi-ai', {
        providers: { ...deepClone(USER_PI_AI_PROVIDERS), openrouter: {} },
      });
    }
  };
  const rawDescribe = settings.describe.bind(settings);
  settings.describe = () => {
    if (externalWriteHappened) throw new Error('probe: describe unreadable in replay window');
    return rawDescribe();
  };
  const outcome = await enabler.run(input);
  // 零 profile 提交：重放未发生（证据读不到 → 零提交，绝不借后来读取重放）。
  const piAiCalls = settings.updateCalls.filter((call) => call.ns === 'llm-pi-ai');
  assert.equal(piAiCalls.length, 1, '取证读失败 → 恰一次冲突调用、零重放');
  assert.equal(piAiCalls[0]!.expectedRevision, 3, '首笔绑定门槛③同一轮的 revision');
  // 零 marker：profile 未提交（未能证明是我们写的）→ 不得落 marker。
  assert.equal(settings.updateCalls.filter((call) => call.ns === 'dsh-build').length, 0, '零 marker');
  assert.ok(settings.user.get('dsh-build')!.login === undefined, '标记确实未写');
  // 用户的 {} 原样未动（我们的空 patch 没有落笔）。
  assert.deepEqual((settings.user.get('llm-pi-ai')!.providers as Json).openrouter, {}, '用户手写 {} 未被认领改写');
  // 如实呈现：①成②败格——凭据已写入是可确证事实，启用未发生；绝不是全成。
  assert.equal(outcome.enabled, false);
  assert.equal(outcome.tone, 'neutral');
  assert.equal(outcome.message, t('login.autoenable.profile_failed'));
  assert.notEqual(outcome.message, t('login.autoenable.all_ok'), '不得报成「已为你启用该路由」');
});

test('describe() 生效值合并断言：新键与 catalog 基线并存、用户键未被合并覆盖', async () => {
  const { settings, enabler, input } = makeEnabler();
  await enabler.run(input);
  const descriptor = settings.describe().find((entry) => entry.ns === 'llm-pi-ai')!;
  const providers = (descriptor.value as Json).providers as Json;
  // base（catalog 默认）与 user 层在生效值里并存。
  assert.deepEqual((providers.demo as Json).models, { default: 'demo-3.0-flash' }, 'base 默认仍在');
  assert.equal((providers.demo as Json).displayName, '我的 Demo', 'user 覆写生效');
  assert.equal((providers.demo as Json).defaultContextWindow, 999);
});


test('SETTINGS_CONFLICT：重读 revision 重放恰好一次（第二次携带重读后的 revision）', async () => {
  const { settings, enabler, input } = makeEnabler();
  settings.updatePlan.set('llm-pi-ai', [CONFLICT]);
  // 并行写者：第一次 update 前 revision 被别人推到 9 → 我们按旧 revision(3)
  // 写即冲突；重放必须带着重读出的 9。
  settings.onUpdate = (ns, call) => {
    if (ns === 'llm-pi-ai' && call === 1) settings.revision.set('llm-pi-ai', 9);
  };
  const outcome = await enabler.run(input);
  assert.equal(outcome.message, t('login.autoenable.all_ok'), '重放成功 → 全成');
  const piAiCalls = settings.updateCalls.filter((call) => call.ns === 'llm-pi-ai');
  assert.equal(piAiCalls.length, 2, '恰两次调用：一次冲突 + 一次重放');
  assert.equal(piAiCalls[0]!.expectedRevision, 3);
  assert.equal(piAiCalls[1]!.expectedRevision, 9, '重放带重读后的 revision');
  assert.deepEqual(piAiCalls[1]!.patch, { providers: { openrouter: {} } }, '重放同一 patch');
  assert.equal(settings.updateCalls.filter((call) => call.ns === 'dsh-build').length, 1, '后续标记照常落笔');
});

test('SETTINGS_CONFLICT 两次：①成②败格——不静默、不再重放、不写标记', async () => {
  const { settings, enabler, input } = makeEnabler();
  settings.updatePlan.set('llm-pi-ai', [CONFLICT, CONFLICT]);
  const outcome = await enabler.run(input);
  assert.equal(outcome.enabled, false);
  assert.equal(outcome.tone, 'neutral', '半成功不报错误色');
  assert.equal(outcome.message, t('login.autoenable.profile_failed'), '如实报「凭据已写入、启用未成功」');
  assert.notEqual(outcome.message, t('login.autoenable.all_ok'), '不得报成完全成功');
  assert.notEqual(outcome.message, t('login.settled.failed'), '不得报成完全失败');
  const piAiCalls = settings.updateCalls.filter((call) => call.ns === 'llm-pi-ai');
  assert.equal(piAiCalls.length, 2, '重放恰好一次（不是循环重试）');
  assert.equal(settings.updateCalls.filter((call) => call.ns === 'dsh-build').length, 0, '恢复动作：不落假账标记');
  assert.ok(settings.user.get('dsh-build')!.login === undefined, '标记确实未写');
});

test('标记写入失败两次：②成③败格——profile 不回滚、后果如实告知', async () => {
  const { settings, enabler, input } = makeEnabler();
  settings.updatePlan.set('dsh-build', [CONFLICT, CONFLICT]);
  const outcome = await enabler.run(input);
  assert.equal(outcome.enabled, true);
  assert.equal(outcome.tone, 'neutral');
  assert.equal(outcome.message, t('login.autoenable.marker_failed'), '如实报「已启用、启用记录未落笔」');
  assert.notEqual(outcome.message, t('login.autoenable.all_ok'));
  assert.notEqual(outcome.message, t('login.settled.failed'));
  const dshBuildCalls = settings.updateCalls.filter((call) => call.ns === 'dsh-build');
  assert.equal(dshBuildCalls.length, 2, '重放恰好一次');
  // 恢复动作：不回滚②（TUI 不持回滚政策）——profile 留在 user 层。
  assert.deepEqual((settings.user.get('llm-pi-ai')!.providers as Json).openrouter, {}, 'profile 保持已写状态');
});


type Listener = (...args: unknown[]) => void;

interface BridgeWorld {
  run: ((interaction: LoginInteraction, key: string) => Promise<void>) | null;
  writeRecord(key: string): void;
  fire(event: string, ...args: unknown[]): void;
  settings: FakeSettings;
  enablerCalls: Parameters<LoginProfileEnabler['run']>[0][];
  events: Array<Record<string, unknown> & { phase?: string }>;
  results: Array<{ text: string; outcome?: string }>;
  bridge: LoginBridge;
  beginRow(rowId: string): Promise<void>;
  waitForClosed(): Promise<void>;
}

function makeBridgeWorld(withEnabler: boolean): BridgeWorld {
  const listeners = new Map<string, Listener[]>();
  const fire = (event: string, ...args: unknown[]): void => {
    for (const listener of listeners.get(event) ?? []) listener(...args);
  };
  const records = new Set<string>();
  const settings = new FakeSettings();
  settings.revision.set('llm-pi-ai', 3);
  settings.user.set('llm-pi-ai', { providers: deepClone(USER_PI_AI_PROVIDERS) });
  settings.revision.set('dsh-build', 7);
  settings.user.set('dsh-build', deepClone(USER_DSH_BUILD));
  const logger = recordingLogger();
  const enablerCalls: Parameters<LoginProfileEnabler['run']>[0][] = [];
  const events: Array<Record<string, unknown> & { phase?: string }> = [];
  const results: Array<{ text: string; outcome?: string }> = [];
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
      pushResult: (text, outcome) => results.push({ text, outcome }),
      resolveRow: (id) => loginRowFromRowId(id) ?? undefined,
      authorization: auth,
      credentials: {
        describeRecord: async (key: string) => ({ configured: records.has(key) }),
      },
      ...(withEnabler
        ? {
            autoEnable: {
              run: async (input: Parameters<LoginProfileEnabler['run']>[0]) => {
                enablerCalls.push(input);
                return new LoginProfileEnabler({ settings, logger }).run(input);
              },
            },
          }
        : {}),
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
    results,
    bridge,
    async beginRow(row: string): Promise<void> {
      assert.equal(bridge.begin(row), 'started');
    },
    async waitForClosed(): Promise<void> {
      const start = Date.now();
      while (!events.some((frame) => frame.phase === 'closed')) {
        if (Date.now() - start > 1000) throw new Error('waitForClosed: no closed frame');
        await new Promise((resolve) => setTimeout(resolve, 5));
      }
    },
  };
  worldRef.world = world;
  return world;
}

const ACCOUNT_ROW_ID = loginRowId({
  provider: 'deepseek',
  source: 'deepseek-account-platform',
  refOrKey: 'default',
  method: 'browser',
});
const FLOW_ROW_ID = loginRowId({
  provider: CATALOG_ID,
  source: 'llm-pi-ai',
  refOrKey: CATALOG_ID,
  method: 'api-key',
});

test('账号臂 authorized：零 TUI 写入（无 profile、无标记），文案维持「该凭据已写入」', async () => {
  const world = makeBridgeWorld(true);
  world.run = async () => undefined; // 账号流结算 authorized（本切片不做 startSignIn，管道照走）
  await world.beginRow(ACCOUNT_ROW_ID);
  await world.waitForClosed();
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(world.enablerCalls.length, 0, '账号行不进自动启用模块');
  assert.equal(world.settings.updateCalls.length, 0, '零 settings 写入');
  assert.equal(world.settings.mutateCalls.length, 0);
  const closed = world.events.find((frame) => frame.phase === 'closed')!;
  const settled = closed.settled as { outcome: string; message: string; tone: string };
  assert.equal(settled.outcome, 'authorized');
  assert.equal(settled.message, t('login.settled.authorized'), '不声称「已为你启用该路由」');
});

test('pi-ai flow 臂 authorized（三门槛全过）：经接线写两笔、文案升级为「已为你启用该路由」', async () => {
  const world = makeBridgeWorld(true);
  world.run = async (interaction, key) => {
    await interaction.prompt({ kind: 'secret', message: 'Enter OpenRouter API key' }).then(() => {
      world.writeRecord(key); // 宿主 flow 的 commit（先于 authorized 结算）
    });
  };
  await world.beginRow(FLOW_ROW_ID);
  const start = Date.now();
  while (world.events.every((frame) => frame.phase !== 'prompting')) {
    if (Date.now() - start > 1000) throw new Error('no prompting frame');
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
  world.bridge.answer('sk-or-test-value');
  await world.waitForClosed();
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(world.enablerCalls.length, 1, 'authorized 分支恰好调一次自动启用');
  assert.equal(world.enablerCalls[0]!.flowKey, FLOW_KEY);
  assert.equal(world.enablerCalls[0]!.baselineConfigured, false, '门槛②输入：基线读');
  assert.equal(world.enablerCalls[0]!.nowConfigured, true, '门槛②输入：authorized 后现读');
  assert.deepEqual(
    world.settings.updateCalls.map((call) => call.ns),
    ['llm-pi-ai', 'dsh-build'],
    '两笔写入经接线落盘',
  );
  const settled = (world.events.find((frame) => frame.phase === 'closed')!.settled as { message: string });
  assert.equal(settled.message, t('login.autoenable.all_ok'));
  const line = world.results.at(-1)!;
  assert.equal(line.outcome, 'success');
});

test('模块防御背板：非 pi-ai flowKey（账号 key 直呼模块）零写入', async () => {
  const { settings, enabler, input } = makeEnabler();
  const outcome = await enabler.run({
    ...input,
    flowKey: 'deepseek-account-platform/default',
    catalogId: 'default',
  });
  assert.equal(outcome.enabled, false);
  assert.equal(outcome.message, t('login.settled.authorized'));
  assert.equal(settings.updateCalls.length, 0, '零写入');
});


test('W19 marker 写前拒绝：保留 login 自写兄弟字段，不静默 success', async () => {
  for (const via of ['run', 'enableOnly'] as const) {
    const { settings, enabler, input } = makeEnabler();
    settings.user.set('dsh-build', { ...USER_DSH_BUILD, login: { customUserNote: 'KEEP USER TEXT' } });
    // Destructive projection tripwire: this reproduces the unsafe boundary if
    // the marker update is called; zero calls proves it is never reached.
    const rawUpdate = settings.update.bind(settings);
    settings.update = async (ns, patch, revision) => {
      if (ns === 'dsh-build') settings.user.set(ns, { ...USER_DSH_BUILD, login: {} });
      await rawUpdate(ns, patch, revision);
    };
    const outcome = via === 'run' ? await enabler.run(input) : await enabler.enableOnly(CATALOG_ID);
    assert.equal(outcome.enabled, true, 'profile was written; no rollback');
    assert.equal(outcome.tone, 'neutral', 'must not silently report complete success');
    assert.ok(outcome.message.includes('customUserNote'), 'explain the refused custom field');
    assert.equal(settings.updateCalls.filter((call) => call.ns === 'dsh-build').length, 0);
    assert.deepEqual(settings.user.get('dsh-build')!.login, { customUserNote: 'KEEP USER TEXT' });
    assert.deepEqual((settings.user.get('llm-pi-ai')!.providers as Json)[CATALOG_ID], {});
  }
});

test('W19 marker 冲突窗口新增兄弟键：拒绝重放，不丢用户字段', async () => {
  const { settings, enabler, input } = makeEnabler();
  settings.updatePlan.set('dsh-build', [CONFLICT]);
  settings.onUpdate = (ns, call) => {
    if (ns === 'dsh-build' && call === 1) {
      settings.user.set(ns, { ...USER_DSH_BUILD, login: { customUserNote: 'ADDED DURING CONFLICT' } });
      settings.revision.set(ns, 8);
    }
  };
  const outcome = await enabler.run(input);
  assert.equal(outcome.tone, 'neutral');
  assert.ok(outcome.message.includes('customUserNote'));
  assert.equal(settings.updateCalls.filter((call) => call.ns === 'dsh-build').length, 1, 'conflict only, zero replay');
  assert.deepEqual(settings.user.get('dsh-build')!.login, { customUserNote: 'ADDED DURING CONFLICT' });
});

test('W19 listing action：真实两端 TS 构造器明确区分 login/logout', () => {
  const login = buildLoginListingEvent([], 1, '').payload as { list: { action?: string } };
  const logout = buildLogoutListingEvent([], 2).payload as { list: { action?: string } };
  assert.equal(login.list.action, 'login');
  assert.equal(logout.list.action, 'logout');
});
