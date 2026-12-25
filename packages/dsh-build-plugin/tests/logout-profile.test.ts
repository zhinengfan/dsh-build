/**
 * 登出（10 / 13b 的 TS 切片）：
 *
 * - 三分支逐支断言（每支的删除目标都按「路由读什么就删什么」，不是「默认删
 *   record」）：①有标记且 profile 仍是 `{}` → 连 profile 一起 unset 并清标
 *   记；②有标记但被用户改写 → 不动 profile、删凭据、清标记、如实告知
 *   （`profileSectionStrictlyEmpty` 判据 + 逐字保留断言）；③无标记 → 保留
 *   profile、零 settings 写入、只删凭据。
 * - 带 `apiKeyEnv` 的一律走引用 `unset`（四行来源矩阵逐行断言），只有无
 *   `apiKeyEnv`（路由读 record）那一支才 `deleteRecord`。
 * record 与有效引用并存时 record 不是该路由的登出目标。
 * - 冲突窗口重放前 guard 重跑：用户在窗口里改写 profile → 零写入。
 * - 唯一登出判据：操作后重新 describe 为空，不是 deleteRecord/unset 返回
 *   成功。
 *
 * 假 settings 搬 login-revoke-guard.test.ts 的宿主语义复刻（base 层 + unset
 * 继承回退）；假 credentials 按宿主 dsh-credentials-local 实测语义
 * （seam-facts §6：unset 后 describe configured:false；deleteRecord 删 store）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Logger } from '@deepseek-ai/cordis';

import { setUiLocale, t } from '../src/i18n.js';
import { loginRowId } from '../src/login.js';
import { LoginProfileEnabler } from '../src/login-profile.js';
import type { LoginProfileSettingsSeam } from '../src/login-profile.js';
import { buildLogoutTargets, runLogout } from '../src/login-logout.js';
import type { LogoutCredentialsSeam, LogoutSettingsSeam } from '../src/login-logout.js';
import { profileSectionStrictlyEmpty } from '../src/login-profile.js';

setUiLocale('zh');

const CATALOG_ID = 'openrouter';
const RECORD_KEY = 'llm-pi-ai/openrouter';
const REF = 'OPENROUTER_API_KEY';
/** record 行与引用行的统一行身份（两表共用 loginRowId；对同一 provider 互斥出现）。 */
const ROW_ID = loginRowId({ provider: CATALOG_ID, source: 'llm-pi-ai', refOrKey: CATALOG_ID });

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

interface MutateCall {
  ns: string;
  ops: { op: string; path: readonly string[] }[];
  expectedRevision: number | undefined;
}

/** 宿主 dsh-settings 语义复刻（行为源：unset 在继承层有值时写回继承值）。 */
class FakeSettings implements LogoutSettingsSeam, LoginProfileSettingsSeam {
  revision = new Map<string, number>();
  user = new Map<string, Json>();
  base = new Map<string, Json>();
  mutatePlan = new Map<string, unknown[]>();
  onMutate: ((ns: string, call: number) => void) | null = null;
  describeThrows = false;
  mutateCalls: MutateCall[] = [];

  describe() {
    if (this.describeThrows) throw new Error('synthetic settings read failure');
    const namespaces = new Set<string>([...this.revision.keys(), ...this.user.keys(), ...this.base.keys()]);
    return [...namespaces].map((ns) => ({
      ns,
      value: deepMerge(deepClone(this.base.get(ns) ?? {}), this.user.get(ns) ?? {}),
      user: deepClone(this.user.get(ns) ?? {}),
      revision: this.revision.get(ns) ?? 0,
    }));
  }

  async update(): Promise<void> {
    throw new Error('logout 路径不应走 update');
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

/** 宿主 dsh-credentials-local 语义复刻（describe 面绝不暴露值）。 */
class FakeCredentials implements LogoutCredentialsSeam {
  records = new Map<string, boolean>();
  refs = new Map<string, { configured: boolean; source: string }>();
  /** unset 后的补位面（.env/继承层回填）；未登记 = unset 后即空。 */
  refAfterUnset: Record<string, { configured: boolean; source: string }> = {};
  deletePlan: unknown[] = [];
  unsetPlan: unknown[] = [];
  keepRecordOnDelete = false;
  deleteCalls: string[] = [];
  unsetCalls: string[] = [];

  async listRecords(): Promise<readonly { key: string }[]> {
    return [...this.records.keys()].map((key) => ({ key }));
  }

  async describeRecord(key: string): Promise<{ configured: boolean }> {
    return { configured: this.records.get(key) === true };
  }

  async describe(ref: string): Promise<{ configured: boolean; source?: string; writable: boolean }> {
    const entry = this.refs.get(ref);
    if (entry === undefined) return { configured: false, writable: true };
    return { configured: entry.configured, source: entry.source, writable: true };
  }

  async deleteRecord(key: string): Promise<void> {
    this.deleteCalls.push(key);
    const plan = this.deletePlan.shift();
    if (plan !== undefined) throw plan;
    if (!this.keepRecordOnDelete) this.records.delete(key);
  }

  async unset(ref: string): Promise<void> {
    this.unsetCalls.push(ref);
    const plan = this.unsetPlan.shift();
    if (plan !== undefined) throw plan;
    const backfill = this.refAfterUnset[ref];
    if (backfill !== undefined) this.refs.set(ref, { ...backfill });
    else this.refs.delete(ref);
  }
}

function recordingLogger(): Logger & { lines: string[] } {
  const lines: string[] = [];
  const push = (message: string) => lines.push(message);
  return { lines, info: push, warn: push, error: push, debug: push } as never;
}

/** 用户手写的 sibling 面（每条测试断言「逐字不变」的基准）。 */
const SIBLING_PROFILE: Json = { displayName: '我的 Demo', compat: { reasoning: true } };
const HANDWRITTEN_PROFILE: Json = { displayName: '用户手写', compat: { reasoning: false } };
const REWRITTEN_PROFILE: Json = { displayName: '用户改写', models: { default: 'x' } };
const USER_DSH_BUILD: Json = { language: 'zh', display: { preset: 'verbose' } };

interface WorldOptions {
  /** llm-pi-ai user 层 providers.openrouter 的内容；undefined = 该键不存在。 */
  profileSection?: Json;
  marker?: boolean;
  record?: boolean;
  ref?: { configured: boolean; source: string } | null;
  refAfterUnset?: { configured: boolean; source: string };
  /** DeepSeek 官方 key 通道：llm-deepseek ns + DEEPSEEK_API_KEY 的引用状态。 */
  official?: { configured: boolean; source: string } | null;
  deletePlan?: unknown[];
  unsetPlan?: unknown[];
  keepRecordOnDelete?: boolean;
  describeThrows?: boolean;
  /** 冲突窗口里的并行写者（首次 llm-pi-ai mutate 前触发）。 */
  onFirstPiMutate?: (settings: FakeSettings) => void;
}

interface World {
  settings: FakeSettings;
  credentials: FakeCredentials;
  logger: Logger & { lines: string[] };
  results: Array<{ text: string; outcome?: string }>;
  /** 真实 enabler（用例替换其 `revoke` 的呈现文案，保留语义分支）。 */
  enabler: LoginProfileEnabler;
  targets(): ReturnType<typeof buildLogoutTargets>;
  run(rowId?: string): Promise<void>;
}

function makeWorld(options: WorldOptions = {}): World {
  const settings = new FakeSettings();
  const providers: Json = { demo: deepClone(SIBLING_PROFILE) };
  if (options.profileSection !== undefined) providers[CATALOG_ID] = deepClone(options.profileSection);
  settings.revision.set('llm-pi-ai', 1);
  settings.user.set('llm-pi-ai', { providers });
  settings.base.set('llm-pi-ai', { providers: { demo: { models: { default: 'demo-3.0-flash' } } } });
  settings.revision.set('dsh-build', 1);
  settings.user.set('dsh-build', {
    ...deepClone(USER_DSH_BUILD),
    ...(options.marker === true ? { login: { autoProfiles: { [CATALOG_ID]: true } } } : {}),
  });
  const credentials = new FakeCredentials();
  if (options.record !== false) credentials.records.set(RECORD_KEY, true);
  if (options.ref !== undefined && options.ref !== null) credentials.refs.set(REF, { ...options.ref });
  if (options.refAfterUnset !== undefined) credentials.refAfterUnset[REF] = { ...options.refAfterUnset };
  if (options.official !== undefined && options.official !== null) {
    settings.revision.set('llm-deepseek', 0);
    settings.user.set('llm-deepseek', { apiKeyEnv: 'DEEPSEEK_API_KEY' });
    credentials.refs.set('DEEPSEEK_API_KEY', { ...options.official });
  }
  if (options.deletePlan !== undefined) credentials.deletePlan = [...options.deletePlan];
  if (options.unsetPlan !== undefined) credentials.unsetPlan = [...options.unsetPlan];
  credentials.keepRecordOnDelete = options.keepRecordOnDelete === true;
  settings.describeThrows = options.describeThrows === true;
  if (options.onFirstPiMutate !== undefined) {
    settings.onMutate = (ns, call) => {
      if (ns === 'llm-pi-ai' && call === 1) options.onFirstPiMutate!(settings);
    };
  }
  const logger = recordingLogger();
  const results: Array<{ text: string; outcome?: string }> = [];
  const enabler = new LoginProfileEnabler({ settings, logger });
  const deps = {
    credentials,
    settings,
    enabler,
    pushResult: (text: string, outcome?: 'success' | 'error' | 'warning') =>
      results.push({ text, ...(outcome === undefined ? {} : { outcome }) }),
    logger,
  };
  return {
    settings,
    credentials,
    logger,
    results,
    enabler,
    targets: () => buildLogoutTargets({ credentials, settings }),
    run: (rowId?: string) => runLogout(deps, rowId ?? ROW_ID),
  };
}

function assertUserSurroundingsUnchanged(w: World): void {
  const providers = w.settings.user.get('llm-pi-ai')!.providers as Json;
  assert.deepEqual(providers.demo, SIBLING_PROFILE, 'sibling profile 逐字不变');
  const dshBuild = w.settings.user.get('dsh-build')!;
  assert.equal(dshBuild.language, 'zh', '用户自己的 dsh-build 设置不被波及');
  assert.deepEqual(dshBuild.display, { preset: 'verbose' });
}


test('分支①：有标记且 profile 仍是 {} → 删凭据 + 连 profile 一起 unset + 清标记，如实报成功', async () => {
  const w = makeWorld({ profileSection: {}, marker: true });
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [RECORD_KEY], '删的是路由读的那个 record');
  assert.equal(w.credentials.records.has(RECORD_KEY), false, 'record 确已离开 store');
  assert.deepEqual(
    w.settings.mutateCalls.map((call) => ({ ns: call.ns, ops: call.ops })),
    [
      { ns: 'llm-pi-ai', ops: [{ op: 'unset', path: ['providers', CATALOG_ID] }] },
      { ns: 'dsh-build', ops: [{ op: 'unset', path: ['login', 'autoProfiles', CATALOG_ID] }] },
    ],
    'profile 与标记两笔 unset，路径逐段核对（W9 的 guarded unset 语义）',
  );
  assert.equal((w.settings.user.get('llm-pi-ai')!.providers as Json)[CATALOG_ID], undefined, '我们写的 {} 已删');
  // 宿主 unset 语义：叶删掉、空容器留存（表：容器可能留存）。
  assert.equal(
    ((w.settings.user.get('dsh-build')!.login as Json).autoProfiles as Json)[CATALOG_ID],
    undefined,
    '标记叶已清',
  );
  assertUserSurroundingsUnchanged(w);
  assert.equal(w.results.length, 1);
  assert.equal(w.results[0]!.text, t('logout.record.removed_reclaimed'));
  assert.equal(w.results[0]!.outcome, 'success');
});

test('分支②：有标记但 profile 被改写 → 不动 profile（逐字保留）、删凭据、只清标记、如实告知', async () => {
  const w = makeWorld({ profileSection: REWRITTEN_PROFILE, marker: true });
  // 判据本身钉死：被改写的段对 profileSectionStrictlyEmpty 为 false（spec 明文
  // 要求本断言用 的这个判据，不得另写比较）。
  const section = (w.settings.user.get('llm-pi-ai')!.providers as Json)[CATALOG_ID];
  assert.equal(profileSectionStrictlyEmpty(section), false, '前置：该段不是 {}（被用户改写）');
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [RECORD_KEY]);
  assert.deepEqual(
    w.settings.mutateCalls.map((call) => ({ ns: call.ns, ops: call.ops })),
    [{ ns: 'dsh-build', ops: [{ op: 'unset', path: ['login', 'autoProfiles', CATALOG_ID] }] }],
    '只清标记那一笔；llm-pi-ai 的 profile 一个字节都不动',
  );
  assert.deepEqual(
    (w.settings.user.get('llm-pi-ai')!.providers as Json)[CATALOG_ID],
    REWRITTEN_PROFILE,
    '用户的改写逐字保留',
  );
  assertUserSurroundingsUnchanged(w);
  assert.equal(w.results[0]!.text, t('logout.record.removed_kept'), '如实告知「已保留你的修改」');
  assert.equal(w.results[0]!.outcome, undefined, '半成功用中性（无 ✓ 前缀）');
});

test('分支③：无标记（用户手写）→ 保留 profile、零 settings 写入、只删凭据', async () => {
  const w = makeWorld({ profileSection: HANDWRITTEN_PROFILE, marker: false });
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [RECORD_KEY], '凭据（路由读的 record）被删');
  assert.equal(w.settings.mutateCalls.length, 0, '零 settings 写入：不发任何 mutate');
  assert.deepEqual(
    (w.settings.user.get('llm-pi-ai')!.providers as Json)[CATALOG_ID],
    HANDWRITTEN_PROFILE,
    '用户手写 profile 逐字保留',
  );
  assertUserSurroundingsUnchanged(w);
  assert.equal(w.results[0]!.text, t('logout.record.removed_unowned'));
  assert.equal(w.results[0]!.outcome, 'success', '凭据删除本身成立');
});

// apiKeyEnv 一律走引用 unset；record 与引用并存时 record 不是目标

test('13b：profile 带 apiKeyEnv 时该路由的登出目标是引用——unset 而非 deleteRecord', async () => {
  const w = makeWorld({ profileSection: { apiKeyEnv: REF }, record: true, ref: { configured: true, source: 'file' } });
  const targets = await w.targets();
  const rowsForProvider = targets.filter((target) => target.provider === CATALOG_ID);
  assert.equal(rowsForProvider.length, 1, '该 provider 恰一行目标');
  assert.equal(rowsForProvider[0]!.type, 'reference', 'record 被引用遮蔽 → 不是登出目标');
  assert.equal(rowsForProvider[0]!.row.kind, 'reference');
  await w.run();
  assert.deepEqual(w.credentials.unsetCalls, [REF], 'unset 的是那个引用');
  assert.deepEqual(w.credentials.deleteCalls, [], 'record 不被删（路由根本不读它）');
  assert.equal(w.settings.mutateCalls.length, 0, '引用臂零 settings 写入（key 备选臂无 profile）');
  assert.equal(w.results[0]!.text, t('logout.ref.removed', { ref: REF }));
  assert.equal(w.results[0]!.outcome, 'success');
});

test('13b 目标集合逐格：引用解析结果 × record 存在的组合', async () => {
  // 引用 configured + record 并存 → 恰一行 reference（configured），record 不成行。
  const both = makeWorld({ profileSection: { apiKeyEnv: REF }, ref: { configured: true, source: 'file' } });
  const bothRows = (await both.targets()).filter((target) => target.provider === CATALOG_ID);
  assert.equal(bothRows.length, 1);
  assert.equal(bothRows[0]!.type, 'reference');
  assert.equal(bothRows[0]!.row.status, 'configured');
  // 引用 configured、无 record → 仍成行（12a 的登出半边）。
  const refOnly = makeWorld({ profileSection: { apiKeyEnv: REF }, record: false, ref: { configured: true, source: 'file' } });
  const refOnlyRows = (await refOnly.targets()).filter((target) => target.provider === CATALOG_ID);
  assert.equal(refOnlyRows.length, 1);
  assert.equal(refOnlyRows[0]!.type, 'reference');
  // 引用未 configured（且 record 被遮蔽）→ 该 provider 零行。
  const refDead = makeWorld({ profileSection: { apiKeyEnv: REF }, ref: { configured: false, source: 'file' } });
  assert.equal((await refDead.targets()).filter((target) => target.provider === CATALOG_ID).length, 0);
  // 无 apiKeyEnv + record 在 → record 行成行（kind flow、configured）。
  const recordOnly = makeWorld({ profileSection: {}, marker: false });
  const recordRows = (await recordOnly.targets()).filter((target) => target.provider === CATALOG_ID);
  assert.equal(recordRows.length, 1);
  assert.equal(recordRows[0]!.type, 'record');
  assert.equal(recordRows[0]!.row.kind, 'flow');
  assert.equal(recordRows[0]!.row.status, 'configured');
  // 无 apiKeyEnv、record 也不在 → 无可删目标。
  const nothing = makeWorld({ profileSection: {}, record: false });
  assert.equal((await nothing.targets()).filter((target) => target.provider === CATALOG_ID).length, 0);
});


test('矩阵 env 行：不调用 unset，如实回报来源（环境遮蔽），不称成功', async () => {
  const w = makeWorld({ profileSection: { apiKeyEnv: REF }, ref: { configured: true, source: 'env' } });
  await w.run();
  assert.deepEqual(w.credentials.unsetCalls, [], 'env 来源不调用 unset');
  assert.deepEqual(w.credentials.deleteCalls, []);
  assert.equal(w.results[0]!.text, t('logout.ref.env', { source: 'env' }));
  assert.equal(w.results[0]!.outcome, undefined, '中性：不是「已登出」的成功');
});

test('矩阵 file 行：unset 后重新 describe 为空才算移除，可称已登出', async () => {
  const w = makeWorld({ profileSection: { apiKeyEnv: REF }, ref: { configured: true, source: 'file' } });
  await w.run();
  assert.deepEqual(w.credentials.unsetCalls, [REF]);
  assert.equal(w.results[0]!.text, t('logout.ref.removed', { ref: REF }));
  assert.equal(w.results[0]!.outcome, 'success');
});

test('矩阵 .env 补位行：unset 后 describe 仍有值 → 报新来源标识，绝不称已登出', async () => {
  const w = makeWorld({
    profileSection: { apiKeyEnv: REF },
    ref: { configured: true, source: 'file' },
    refAfterUnset: { configured: true, source: 'project-env' },
  });
  await w.run();
  assert.deepEqual(w.credentials.unsetCalls, [REF], '托管层确实 unset 过');
  assert.equal(w.results[0]!.text, t('logout.ref.backfill', { source: 'project-env' }), '报新来源标识');
  assert.equal(w.results[0]!.outcome, undefined, '不得报成功');
  assert.notEqual(w.results[0]!.text, t('logout.ref.removed', { ref: REF }), '不是「已登出」文案');
});

test('矩阵 仅 .env 行：project-env/user-env 来源不 unset，报出来源标识', async () => {
  const w = makeWorld({ profileSection: { apiKeyEnv: REF }, ref: { configured: true, source: 'user-env' } });
  await w.run();
  assert.deepEqual(w.credentials.unsetCalls, []);
  assert.equal(w.results[0]!.text, t('logout.ref.envfile', { source: 'user-env' }));
  assert.equal(w.results[0]!.outcome, undefined);
});

test('矩阵 configured:false 行（经官方行）：无操作，中性提示「当前没有该凭据」', async () => {
  // pi-ai 的 apiKeyEnv 行引用未配置时不成行（spec：目标集合要求「引用
  // configured」），configured:false 臂的可达路径是恒在列的 DeepSeek 官方
  // 引用行（status not-configured 也在列， 12b 同款）。
  const officialRowId = loginRowId({ provider: 'deepseek', source: 'llm-deepseek', refOrKey: 'official' });
  const w = makeWorld({ official: { configured: false, source: 'file' } });
  const targets = await w.targets();
  const official = targets.find((target) => target.provider === 'deepseek');
  assert.ok(official !== undefined, '官方行未配置也在列（configured:false 臂的可达路径）');
  assert.equal(official!.row.status, 'not-configured');
  await w.run(officialRowId);
  assert.deepEqual(w.credentials.unsetCalls, []);
  assert.deepEqual(w.credentials.deleteCalls, []);
  assert.equal(w.results[0]!.text, t('logout.ref.not_configured'));
  assert.equal(w.results[0]!.outcome, undefined);
});


test('冲突窗口里 profile 被改写 → 重放前归属复检拦下：profile 逐字保留、只清标记、删凭据', async () => {
  const rewritten: Json = { displayName: '窗口改写' };
  const w = makeWorld({
    profileSection: {},
    marker: true,
    onFirstPiMutate: (settings) => {
      // 并行写者：推走 revision（制造 SETTINGS_CONFLICT）并把同 id 改写为用户内容。
      settings.revision.set('llm-pi-ai', 9);
      settings.user.set('llm-pi-ai', { providers: { demo: deepClone(SIBLING_PROFILE), [CATALOG_ID]: deepClone(rewritten) } });
    },
  });
  w.settings.mutatePlan.set('llm-pi-ai', [CONFLICT]);
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [RECORD_KEY], '凭据照删');
  const piCalls = w.settings.mutateCalls.filter((call) => call.ns === 'llm-pi-ai');
  assert.equal(piCalls.length, 1, '冲突后零重放（重放前 guard 重跑不过 → 零写入）');
  assert.deepEqual(
    (w.settings.user.get('llm-pi-ai')!.providers as Json)[CATALOG_ID],
    rewritten,
    '冲突窗口里的用户编辑逐字保留',
  );
  assert.equal(
    ((w.settings.user.get('dsh-build')!.login as Json).autoProfiles as Json)[CATALOG_ID],
    undefined,
    '标记是我们写的，照清（叶删除、空容器留存）',
  );
  assert.equal(w.results[0]!.text, t('logout.record.removed_kept'));
  assert.equal(w.results[0]!.outcome, undefined);
});


test('deleteRecord 抛错：如实报错、零 settings 写入、profile 不动', async () => {
  const w = makeWorld({
    profileSection: {},
    marker: true,
    deletePlan: [new Error('store unavailable')],
  });
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [RECORD_KEY], '删除被尝试过');
  assert.equal(w.credentials.records.has(RECORD_KEY), true, 'record 仍在');
  assert.equal(w.settings.mutateCalls.length, 0, '凭据没删成 → 不回收配置（状态保持可重试）');
  assert.equal(w.results[0]!.outcome, 'error');
  assert.equal(w.results[0]!.text, t('logout.record.delete_failed', { message: 'store unavailable' }));
});

test('删除后重读仍 configured：不视为已登出（R9：操作成功 ≠ 移除成功）', async () => {
  const w = makeWorld({ profileSection: {}, marker: true, keepRecordOnDelete: true });
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [RECORD_KEY]);
  assert.equal(w.settings.mutateCalls.length, 0, '未确认移除前不回收配置');
  assert.equal(w.results[0]!.text, t('logout.record.still_there'));
  assert.equal(w.results[0]!.outcome, 'error');
});

test('settings 读失败：零删除、明确告知状态不可确认（读不到 ≠ 没有；W12 F2）', async () => {
  // probe 局面（settingsReadFailsWithReference）：profile 已带
  // apiKeyEnv（路由读引用、record 被遮蔽）。修复前 describe 抛错被降级成
  // 空 Map → record 被当成登出目标删掉——用户没登出，备用凭据却没了。
  const w = makeWorld({ profileSection: { apiKeyEnv: REF }, marker: true, describeThrows: true });
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [], '读失败 → 零删除（读不到不等于没有）');
  assert.equal(w.credentials.records.has(RECORD_KEY), true, 'record 原样保留');
  assert.equal(w.settings.mutateCalls.length, 0, '零 settings 写入');
  assert.equal(w.results[0]!.text, t('logout.record.state_unverifiable'), '明确告知「状态不可确认，未做任何删除」');
  assert.equal(w.results[0]!.outcome, 'warning');
});


test('行 id 不在现算目标集合（并发删除/改写）→ 中性提示，零操作', async () => {
  const w = makeWorld({ profileSection: { apiKeyEnv: REF }, ref: { configured: false, source: 'file' } });
  await w.run(ROW_ID);
  assert.deepEqual(w.credentials.unsetCalls, []);
  assert.deepEqual(w.credentials.deleteCalls, []);
  assert.equal(w.results[0]!.text, t('logout.target_gone'));
  assert.equal(w.results[0]!.outcome, undefined);
});


/**
 * 把 enabler.revoke 的**呈现文案**换掉（真实实现照跑：语义分支与记账都不
 * 动），用于证明 `reclaimResult` 不再拿 message 做等值判据。
 */
function rewordRevokeMessage(w: World, reword: (real: string) => string): void {
  const real = w.enabler.revoke.bind(w.enabler);
  w.enabler.revoke = async (id: string) => {
    const outcome = await real(id);
    return { ...outcome, message: reword(outcome.message) };
  };
}

test('P2-2：回收分支由语义 reason 决定 —— 改文案/换语言不改变业务分类', async () => {
  // ① 无归属标记（marker 在 logout 取完证、revoke 自己取证前的异步窗口里被
  //    并行写者清掉）的 message 被换成另一种语言：仍按「没有本工具的启用记
  //    录」呈现（改文案前：message 不等值 → 落进不确定格）。
  const unowned = makeWorld({ profileSection: {}, marker: true });
  const realRevoke = unowned.enabler.revoke.bind(unowned.enabler);
  unowned.enabler.revoke = async (id: string) => {
    const autoProfiles = (unowned.settings.user.get('dsh-build')!.login as Json).autoProfiles as Json;
    delete autoProfiles[CATALOG_ID];
    const outcome = await realRevoke(id);
    return { ...outcome, message: 'no auto-enable record owned by this tool' };
  };
  await unowned.run();
  assert.equal(
    unowned.results[0]!.text,
    t('logout.record.removed_unowned'),
    '分类仍按未归属格（改文案前：message 不等值 → 落进不确定格）',
  );
  assert.equal(unowned.results[0]!.outcome, 'success');

  // ② profile 被用户改写（只清标记）的 message 换成另一种措辞：仍是「已保留
  //    你的修改」。
  const kept = makeWorld({ profileSection: REWRITTEN_PROFILE, marker: true });
  rewordRevokeMessage(kept, () => 'kept the user-edited profile section');
  await kept.run();
  assert.equal(kept.results[0]!.text, t('logout.record.removed_kept'));
  assert.equal(kept.results[0]!.outcome, undefined);

  // ③ 冲突窗口里归属标记失效 → profile 零提交：换成另一种措辞仍是「回收已停」。
  const lost = makeWorld({
    profileSection: {},
    marker: true,
    onFirstPiMutate: (settings) => {
      // 并行写者：推走 revision（制造 SETTINGS_CONFLICT）并清掉归属标记。
      settings.revision.set('llm-pi-ai', 9);
      const autoProfiles = (settings.user.get('dsh-build')!.login as Json).autoProfiles as Json;
      delete autoProfiles[CATALOG_ID];
    },
  });
  lost.settings.mutatePlan.set('llm-pi-ai', [CONFLICT]);
  rewordRevokeMessage(lost, () => 'ownership lost in the conflict window');
  await lost.run();
  assert.equal(lost.results[0]!.text, t('logout.record.reclaim_stopped'));
  assert.equal(lost.results[0]!.outcome, undefined);

  // ④ 重放取证读失败（状态不可确认）→ warning：换成另一种措辞仍是该格。
  const unconfirmed = makeWorld({ profileSection: {}, marker: true });
  unconfirmed.settings.mutatePlan.set('llm-pi-ai', [CONFLICT]);
  unconfirmed.settings.onMutate = (ns, call) => {
    if (ns === 'llm-pi-ai' && call === 1) unconfirmed.settings.describeThrows = true;
  };
  rewordRevokeMessage(unconfirmed, () => 'state could not be confirmed');
  await unconfirmed.run();
  assert.equal(unconfirmed.results[0]!.text, t('logout.record.reclaim_unconfirmed'));
  assert.equal(unconfirmed.results[0]!.outcome, 'warning');

  // ⑤ 反向：真实语义是「回收完成」，但 message 被**伪造成**未归属格的文案 ——
  //    不得因此按未归属呈现（改文案前：message 等值 → 误报 removed_unowned）。
  const revoked = makeWorld({ profileSection: {}, marker: true });
  rewordRevokeMessage(revoked, () => t('login.autoenable.revoke_unowned'));
  await revoked.run();
  assert.equal(
    revoked.results[0]!.text,
    t('logout.record.removed_reclaimed'),
    '分类只看语义 reason，message 伪装无效',
  );
  assert.equal(revoked.results[0]!.outcome, 'success');
});
