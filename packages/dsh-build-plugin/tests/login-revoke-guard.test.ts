/**
 * （数据损失面修复）：撤销归属证明 + 门槛②收窄 + finalize 窗口留痕。
 *
 * userSameIdAndMarker / userSameIdNoMarker / markerOnly / bothOwned / revokeConflict，
 * 外加 继承层两格与桥级 // 反例。每条断言针对修复前行为必然失败
 * （修复前 revoke 盲删整格、门槛②吃事件、finalize 窗口吞通知）。
 *
 * FakeSettings 按宿主 dsh-settings 实测语义搭（比 login-profile.test.ts 的
 * 复刻多两条宿主行为，它们正是 的行为来源）：
 * - `describe()` 同时给 raw `user` 层与 base∪user 合并生效值；
 * - mutate 的 unset 在**继承层有值时写回继承值**（settings lib applyPathOp：
 *   `inherited === undefined ? unset : set inherited`），不是删键。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Logger } from '@deepseek-ai/cordis';

import { setUiLocale, t } from '../src/i18n.js';
import { loginRowFromRowId, loginRowId } from '../src/login.js';
import { LoginBridge } from '../src/login-bridge.js';
import type { LoginBeginRequest, LoginInteraction } from '../src/login-bridge.js';
import { LoginProfileEnabler } from '../src/login-profile.js';
import type { LoginProfileSettingsSeam } from '../src/login-profile.js';

setUiLocale('zh');

const CATALOG_ID = 'openrouter';
const FLOW_KEY = 'llm-pi-ai/openrouter';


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

class FakeSettings implements LoginProfileSettingsSeam {
  revision = new Map<string, number>();
  user = new Map<string, Json>();
  base = new Map<string, Json>();
  updatePlan = new Map<string, unknown[]>();
  mutatePlan = new Map<string, unknown[]>();
  /** 每次 update/mutate 前触发（call 从 1 起）——模拟窗口里的并行写者/删除者。 */
  onUpdate: ((ns: string, call: number) => void) | null = null;
  onMutate: ((ns: string, call: number) => void) | null = null;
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
    this.onMutate?.(ns, call);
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
        // 宿主 applyPathOp（dsh-settings lib）：unset 在继承层有值时改为
        // 「set 继承值」——键没删掉，user 层反而被写入继承内容（行为源）。
        const inherited = deepGet(this.base.get(ns) ?? {}, op.path);
        deepDelete(section, op.path);
        if (inherited !== undefined) {
          let node: unknown = section;
          for (const key of op.path.slice(0, -1)) {
            if (node === null || typeof node !== 'object') break;
            const next = (node as Json)[key];
            node = next !== null && typeof next === 'object' ? next : ((node as Json)[key] = {});
          }
          if (node !== null && typeof node === 'object') {
            (node as Json)[op.path[op.path.length - 1]!] = deepClone(inherited);
          }
        }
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

interface WorldOptions {
  piUser?: Json;
  piBase?: Json;
  buildUser?: Json;
  buildBase?: Json;
}

function makeWorld(options: WorldOptions = {}): {
  settings: FakeSettings;
  logger: Logger & { lines: string[] };
  enabler: LoginProfileEnabler;
} {
  const settings = new FakeSettings();
  settings.revision.set('llm-pi-ai', 1);
  if (options.piUser !== undefined) settings.user.set('llm-pi-ai', deepClone(options.piUser));
  if (options.piBase !== undefined) settings.base.set('llm-pi-ai', deepClone(options.piBase));
  settings.revision.set('dsh-build', 1);
  if (options.buildUser !== undefined) settings.user.set('dsh-build', deepClone(options.buildUser));
  if (options.buildBase !== undefined) settings.base.set('dsh-build', deepClone(options.buildBase));
  const logger = recordingLogger();
  return { settings, logger, enabler: new LoginProfileEnabler({ settings, logger }) };
}

const HANDWRITTEN: Json = { displayName: 'HANDWRITTEN', compat: { reasoning: false } };


test('userSameIdAndMarker：标记在但同 id profile 被用户改写 → 不动 profile、只清标记、如实呈现「已保留」', async () => {
  const { settings, enabler } = makeWorld({
    piUser: { providers: { demo: { displayName: 'USER' }, openrouter: deepClone(HANDWRITTEN) } },
    buildUser: { language: 'zh', login: { autoProfiles: { openrouter: true } } },
  });
  const outcome = await enabler.revoke(CATALOG_ID);
  // 归属证明：profile 原始 user 段 ≠ {}（用户改写过）→ 绝不 unset。
  assert.deepEqual(
    settings.mutateCalls.map((call) => ({ ns: call.ns, ops: call.ops })),
    [{ ns: 'dsh-build', ops: [{ op: 'unset', path: ['login', 'autoProfiles', 'openrouter'] }] }],
    '只清标记那一笔；llm-pi-ai 的 profile 一个字节都不动',
  );
  assert.equal(outcome.profileRemoved, false, '用户的 profile 不是「已移除」');
  assert.equal(outcome.markerRemoved, true);
  assert.equal(outcome.tone, 'neutral');
  assert.equal(outcome.message, t('login.autoenable.revoke_profile_kept'), '如实呈现「改写过、已保留」');
  assert.notEqual(outcome.message, t('login.autoenable.revoked'));
  // 用户内容逐字保留。
  const providers = settings.user.get('llm-pi-ai')!.providers as Json;
  assert.deepEqual(providers.openrouter, HANDWRITTEN, '用户同 id 改写内容一字不动');
  assert.deepEqual(providers.demo, { displayName: 'USER' });
  const login = (settings.user.get('dsh-build')!.login as Json).autoProfiles as Json;
  assert.equal(login.openrouter, undefined, '我们写的标记已清');
  assert.equal(settings.user.get('dsh-build')!.language, 'zh');
});

test('userSameIdNoMarker：没有归属标记（用户手写）→ 零写入、profile 保留、只如实告知', async () => {
  const { settings, enabler } = makeWorld({
    piUser: { providers: { openrouter: { displayName: 'HANDWRITTEN' } } },
    buildUser: { language: 'zh' },
  });
  const outcome = await enabler.revoke(CATALOG_ID);
  assert.equal(settings.mutateCalls.length, 0, '零写入：不删用户手写的 profile，也不发任何 mutate');
  assert.equal(outcome.profileRemoved, false);
  assert.equal(outcome.markerRemoved, false);
  assert.equal(outcome.tone, 'neutral');
  assert.equal(outcome.message, t('login.autoenable.revoke_unowned'), '如实告知「没有本工具的启用记录」');
  assert.deepEqual(
    (settings.user.get('llm-pi-ai')!.providers as Json).openrouter,
    { displayName: 'HANDWRITTEN' },
    '无标记的用户 profile 逐字保留',
  );
});

test('markerOnly：标记在、本层 profile 缺席 → 只清标记，不发空 unset（继承回退会写 user 层）', async () => {
  const { settings, enabler } = makeWorld({
    piUser: { providers: { demo: { displayName: 'USER' } } },
    buildUser: { language: 'zh', login: { autoProfiles: { openrouter: true } } },
  });
  const outcome = await enabler.revoke(CATALOG_ID);
  assert.deepEqual(
    settings.mutateCalls.map((call) => call.ns),
    ['dsh-build'],
    'llm-pi-ai 无可删键 → 不发 unset（修复前会盲发并可能写回继承值）',
  );
  assert.equal(outcome.tone, 'success');
  assert.equal(outcome.message, t('login.autoenable.revoked'));
  assert.equal(outcome.profileRemoved, true, '生效值里没有该 profile（操作后状态）');
  assert.equal(outcome.markerRemoved, true);
  assert.deepEqual((settings.user.get('llm-pi-ai')!.providers as Json).demo, { displayName: 'USER' });
});

test('bothOwned：标记在且 profile 严格 {}（我们写的原样）→ 两笔 unset、完全回收', async () => {
  const { settings, enabler } = makeWorld({
    piUser: { providers: { demo: { displayName: 'USER' }, openrouter: {} } },
    buildUser: { language: 'zh', login: { autoProfiles: { openrouter: true } } },
  });
  const outcome = await enabler.revoke(CATALOG_ID);
  assert.deepEqual(
    settings.mutateCalls.map((call) => ({ ns: call.ns, ops: call.ops })),
    [
      { ns: 'llm-pi-ai', ops: [{ op: 'unset', path: ['providers', 'openrouter'] }] },
      { ns: 'dsh-build', ops: [{ op: 'unset', path: ['login', 'autoProfiles', 'openrouter'] }] },
    ],
    '恰好两笔 unset，路径逐段核对',
  );
  assert.equal(outcome.profileRemoved, true);
  assert.equal(outcome.markerRemoved, true);
  assert.equal(outcome.tone, 'success');
  assert.equal(outcome.message, t('login.autoenable.revoked'));
  const providers = settings.user.get('llm-pi-ai')!.providers as Json;
  assert.equal(providers.openrouter, undefined, '我们写的 {} 已删');
  assert.deepEqual(providers.demo, { displayName: 'USER' }, 'sibling 不被波及');
  assert.equal(settings.user.get('dsh-build')!.language, 'zh');
});

test('revokeConflict：冲突窗口里 profile 被改写 → 重放前归属复检拦下，盲重放删不掉用户新字段', async () => {
  const { settings, enabler } = makeWorld({
    piUser: { providers: { openrouter: {} } },
    buildUser: { login: { autoProfiles: { openrouter: true } } },
  });
  settings.mutatePlan.set('llm-pi-ai', [CONFLICT]);
  settings.onMutate = (ns, call) => {
    if (ns === 'llm-pi-ai' && call === 1) {
      // 并行写者：推走 revision（制造冲突）并把同 id profile 改写成用户内容。
      settings.revision.set('llm-pi-ai', 9);
      settings.user.set('llm-pi-ai', { providers: { openrouter: { displayName: 'USER EDIT AT REVOKE CONFLICT' } } });
    }
  };
  const outcome = await enabler.revoke(CATALOG_ID);
  const piCalls = settings.mutateCalls.filter((call) => call.ns === 'llm-pi-ai');
  assert.equal(piCalls.length, 1, '冲突后零重放（修复前：重读 revision 盲重放第二笔，删掉用户新字段）');
  assert.deepEqual(
    (settings.user.get('llm-pi-ai')!.providers as Json).openrouter,
    { displayName: 'USER EDIT AT REVOKE CONFLICT' },
    '冲突窗口里的用户编辑逐字保留',
  );
  assert.equal(outcome.profileRemoved, false);
  assert.equal(outcome.markerRemoved, true, '标记是我们写的，照清');
  assert.equal(outcome.tone, 'neutral');
  assert.equal(outcome.message, t('login.autoenable.revoke_profile_kept'));
});


test('inheritedProfile：unset 后继承层补位 → 生效 profile 仍在，不报 success/已移除', async () => {
  const { settings, enabler } = makeWorld({
    piUser: { providers: { openrouter: {} } },
    piBase: { providers: { openrouter: { displayName: 'INHERITED' } } },
    buildUser: { login: { autoProfiles: { openrouter: true } } },
  });
  const outcome = await enabler.revoke(CATALOG_ID);
  // 宿主 unset 语义：继承层有值 → 写回继承值（键未删，user 层被改写为继承内容）。
  assert.deepEqual(
    (settings.user.get('llm-pi-ai')!.providers as Json).openrouter,
    { displayName: 'INHERITED' },
    '生效状态如实：user 层被宿主写回继承值',
  );
  assert.equal(outcome.profileRemoved, false, '不得报 removed=true（生效 profile 仍在）');
  assert.equal(outcome.tone, 'neutral', '不得报完全成功');
  assert.notEqual(outcome.message, t('login.autoenable.revoked'), '不得说「已移除」');
  assert.equal(outcome.message, t('login.autoenable.revoke_inherited'), '如实呈现继承层仍在提供配置');
  assert.equal(outcome.markerRemoved, true, '标记本身清掉了');
});

test('inheritedMarker：标记只在继承层（user 层没有）→ 不当归属凭据、零写入', async () => {
  const { settings, enabler } = makeWorld({
    piUser: { providers: { openrouter: {} } },
    buildBase: { login: { autoProfiles: { openrouter: true } } },
  });
  const outcome = await enabler.revoke(CATALOG_ID);
  assert.equal(settings.mutateCalls.length, 0, '零写入：我们只写过 user 层，base 层的标记不是我们的凭据');
  assert.equal(outcome.profileRemoved, false);
  assert.equal(outcome.markerRemoved, false);
  assert.equal(outcome.message, t('login.autoenable.revoke_unowned'));
  assert.deepEqual((settings.user.get('llm-pi-ai')!.providers as Json).openrouter, {}, '本层 profile 不动');
});

test('inheritedMarkerStuck：user 层标记清了但继承层重断言 → 不报完全成功', async () => {
  const { settings, enabler } = makeWorld({
    piUser: { providers: { openrouter: {} } },
    buildUser: { login: { autoProfiles: { openrouter: true } } },
    buildBase: { login: { autoProfiles: { openrouter: true } } },
  });
  const outcome = await enabler.revoke(CATALOG_ID);
  // 宿主 unset 语义：user 层标记清掉后被写回继承值 true。
  const login = (settings.user.get('dsh-build')!.login as Json).autoProfiles as Json;
  assert.equal(login.openrouter, true, '继承层的标记补位写回（宿主语义，如实呈现）');
  assert.equal(outcome.markerRemoved, false, '不得报 markerRemoved=true');
  assert.equal(outcome.profileRemoved, true, 'profile 无继承层，确实删掉了');
  assert.equal(outcome.tone, 'neutral');
  assert.notEqual(outcome.message, t('login.autoenable.revoked'));
  assert.equal(outcome.message, t('login.autoenable.revoke_inherited'));
});


type Listener = (...args: unknown[]) => void;

interface BridgeWorld {
  run: ((interaction: LoginInteraction, key: string) => Promise<void>) | null;
  writeRecord(key: string): void;
  fire(event: string, ...args: unknown[]): void;
  settings: FakeSettings;
  records: Set<string>;
  events: Array<Record<string, unknown> & { phase?: string }>;
  results: Array<{ text: string; outcome?: string }>;
  bridge: LoginBridge;
  waitForClosed(): Promise<void>;
  waitFor(predicate: () => boolean): Promise<void>;
}

function makeBridgeWorld(options: {
  /** describeRecord 的定制（基线读失败等）；缺省按 records 集合回答。 */
  describeRecord?: (key: string, call: number) => Promise<{ configured: boolean }>;
} = {}): BridgeWorld {
  const listeners = new Map<string, Listener[]>();
  const fire = (event: string, ...args: unknown[]): void => {
    for (const listener of listeners.get(event) ?? []) listener(...args);
  };
  const records = new Set<string>();
  const settings = new FakeSettings();
  settings.revision.set('llm-pi-ai', 1);
  settings.user.set('llm-pi-ai', { providers: {} });
  settings.revision.set('dsh-build', 1);
  const logger = recordingLogger();
  const events: Array<Record<string, unknown> & { phase?: string }> = [];
  const results: Array<{ text: string; outcome?: string }> = [];
  const worldRef: { world: BridgeWorld | null } = { world: null };
  const auth = {
    async begin(request: LoginBeginRequest) {
      if (worldRef.world!.run !== null) await worldRef.world!.run(request.interaction, request.key);
      return { status: 'authorized' as const };
    },
    cancel() {},
    list() {
      return [];
    },
  };
  let describeCalls = 0;
  const bridge = new LoginBridge(
    {
      pushControl: (event) => events.push(event.payload as never),
      pushResult: (text, outcome) => results.push({ text, outcome }),
      resolveRow: (id) => loginRowFromRowId(id) ?? undefined,
      authorization: auth,
      credentials: {
        describeRecord: async (key: string) => {
          describeCalls += 1;
          if (options.describeRecord !== undefined) return options.describeRecord(key, describeCalls);
          return { configured: records.has(key) };
        },
      },
      autoEnable: new LoginProfileEnabler({ settings, logger }),
      logger,
      onSettled: () => () => {},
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
    records,
    events,
    results,
    bridge,
    async waitForClosed(): Promise<void> {
      const start = Date.now();
      while (!events.some((frame) => frame.phase === 'closed')) {
        if (Date.now() - start > 1000) throw new Error('waitForClosed: no closed frame');
        await new Promise((resolve) => setTimeout(resolve, 5));
      }
    },
    async waitFor(predicate: () => boolean): Promise<void> {
      const start = Date.now();
      while (!predicate()) {
        if (Date.now() - start > 1000) throw new Error('waitFor: condition not met');
        await new Promise((resolve) => setTimeout(resolve, 5));
      }
    },
  };
  worldRef.world = world;
  return world;
}

const FLOW_ROW_ID = loginRowId({
  provider: CATALOG_ID,
  source: 'llm-pi-ai',
  refOrKey: CATALOG_ID,
  method: 'api-key',
});

test('门槛②收窄（R5）：record 基线已存在、宿主同值 modifyRecord 也发事件 → 零写入', async () => {
  const world = makeBridgeWorld();
  world.records.add(FLOW_KEY); // begin 之前就 configured：基线读 = true
  world.run = async (_interaction, key) => {
    // 宿主 direct modifyRecord 对同值写入也发事件（credentials-local 无值
    // 比较、写后无条件 notify）——修复前这个事件会被当成「值不同」实证。
    world.fire('credentials/record-updated', key);
  };
  assert.equal(world.bridge.begin(FLOW_ROW_ID), 'started');
  await world.waitForClosed();
  await world.waitFor(() => world.events.some((frame) => frame.phase === 'closed'));
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(world.settings.updateCalls.length, 0, '事件不再是「值不同」实证：零写入');
  assert.equal(world.settings.mutateCalls.length, 0);
  const settled = world.events.find((frame) => frame.phase === 'closed')!.settled as { message: string; tone: string };
  assert.equal(settled.message, t('login.settled.authorized'), '维持「该凭据已写入」，不声称启用');
  assert.equal(settled.tone, 'success');
});

test('基线读失败（R6）：fail-closed 零写入、如实呈现「无法确认此前状态」', async () => {
  const world = makeBridgeWorld({
    describeRecord: async (key, call) => {
      if (call === 1) throw new Error('synthetic baseline read unavailable');
      return { configured: true };
    },
  });
  world.run = async (_interaction, key) => {
    world.records.add(key); // authorized 后现读 configured=true
  };
  assert.equal(world.bridge.begin(FLOW_ROW_ID), 'started');
  await world.waitForClosed();
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(world.settings.updateCalls.length, 0, '基线读不到 → fail-closed 零自动写');
  const settled = world.events.find((frame) => frame.phase === 'closed')!.settled as { message: string; tone: string };
  assert.equal(settled.tone, 'neutral');
  assert.equal(settled.message, t('login.autoenable.baseline_unknown'));
});

test('finalize 窗口内 record 被删（R7）：结算后必须呈现「该凭据已被删除」，不得只报全成', async () => {
  const world = makeBridgeWorld();
  world.run = async (interaction, key) => {
    await interaction.prompt({ kind: 'secret', message: 'Enter API key' });
    world.writeRecord(key); // ①宿主 flow 的 commit（先于 authorized 结算）
  };
  // 自动启用写 profile 的 await 窗口里，外部删除 record（同步发事件）。
  world.settings.onUpdate = (ns, call) => {
    if (ns === 'llm-pi-ai' && call === 1) {
      world.records.delete(FLOW_KEY);
      world.fire('credentials/record-updated', FLOW_KEY);
    }
  };
  assert.equal(world.bridge.begin(FLOW_ROW_ID), 'started');
  await new Promise((resolve) => setTimeout(resolve, 5));
  world.bridge.answer('sk-or-test-value');
  await world.waitForClosed();
  // 修复前：窗口内事件既不记也不呈现——只有一行全成文案。
  await world.waitFor(() => world.results.some((r) => r.text === t('login.record.deleted')));
  const settled = world.events.find((frame) => frame.phase === 'closed')!.settled as { message: string };
  assert.equal(settled.message, t('login.autoenable.all_ok'), '写入本身成功的事实照常陈述');
  assert.equal(
    world.results.at(-1)!.text,
    t('login.record.deleted'),
    '窗口内的删除必须在结算后补一条事实',
  );
});
