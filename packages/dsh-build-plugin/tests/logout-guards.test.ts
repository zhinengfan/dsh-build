/**
 * （登出修复切片）：删错目标 / 归属重放 / 事后确认。
 *
 * `settingsReadFailsWithReference`：settings 读失败 ≠ 没有 profile ——
 *   读失败必须零删除（修复前把「读不到」当「没有」，删掉被 apiKeyEnv 遮蔽、
 *   路由根本不读的 record——用户没登出，备用凭据却没了）。
 * `routeChangedDuringScan`：列表扫描期间 profile 改成引用路由 → 写前
 *   按同一身份重新验证路由，拒绝过期删除（修复前凭旧快照 deleteRecord）。
 * `markerLostDuringProfileConflict`：profile unset 的冲突重放必须
 *   同时复检归属标记与内容（修复前只复检内容——唯一归属凭据已失效仍回收）。
 * `referenceChangedDuringUnset`：unset 窗口里引用绑定换到别的凭据 →
 *   路由仍可用，不得报「已登出」。
 * `recordReappearsDuringReclaim`：回收期间 record 被独立写者写回 →
 *   报结果前重新确认，不得沿用删除前的判定。
 *
 * 假 settings/credentials 语义复刻同 logout-profile.test.ts（宿主 dsh-settings
 * 的 base 层 + unset 继承回退、SETTINGS_CONFLICT 判据；dsh-credentials-local
 * 的 describe 面不暴露值）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Logger } from '@deepseek-ai/cordis';

import { setUiLocale, t } from '../src/i18n.js';
import { loginRowId } from '../src/login.js';
import { LoginProfileEnabler } from '../src/login-profile.js';
import type { LoginProfileSettingsSeam } from '../src/login-profile.js';
import { runLogout, buildLogoutUnreadableEvent } from '../src/login-logout.js';
import type { LogoutCredentialsSeam, LogoutSettingsSeam } from '../src/login-logout.js';

setUiLocale('zh');

const CATALOG_ID = 'openrouter';
const RECORD_KEY = 'llm-pi-ai/openrouter';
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

class FakeSettings implements LogoutSettingsSeam, LoginProfileSettingsSeam {
  revision = new Map<string, number>();
  user = new Map<string, Json>();
  base = new Map<string, Json>();
  mutatePlan = new Map<string, unknown[]>();
  onMutate: ((ns: string, call: number) => void) | null = null;
  /** boolean = 恒抛；函数 = 每次调用现问（按调用序精确定位执行前预读）。 */
  describeThrows: boolean | (() => boolean) = false;
  mutateCalls: MutateCall[] = [];

  describe() {
    const gate = this.describeThrows;
    if (typeof gate === 'function' ? gate() : gate) throw new Error('synthetic settings read failure');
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

class FakeCredentials implements LogoutCredentialsSeam {
  records = new Map<string, boolean>();
  refs = new Map<string, { configured: boolean; source: string }>();
  deleteCalls: string[] = [];
  unsetCalls: string[] = [];
  /** listRecords 前触发（扫描窗口里的并行写者）。 */
  onListRecords: (() => void) | null = null;

  async listRecords(): Promise<readonly { key: string }[]> {
    this.onListRecords?.();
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
    this.records.delete(key);
  }

  async unset(ref: string): Promise<void> {
    this.unsetCalls.push(ref);
    this.refs.delete(ref);
  }
}

function recordingLogger(): Logger & { lines: string[] } {
  const lines: string[] = [];
  const push = (message: string) => lines.push(message);
  return { lines, info: push, warn: push, error: push, debug: push } as never;
}

/** 用户手写的 sibling 面（窗口类测试断言「逐字不变」的基准）。 */
const SIBLING_PROFILE: Json = { displayName: '我的 Demo', compat: { reasoning: true } };
const USER_DSH_BUILD: Json = { language: 'zh', display: { preset: 'verbose' } };

interface WorldOptions {
  /** llm-pi-ai user 层 providers.openrouter 的内容；undefined = 该键不存在。 */
  profileSection?: Json;
  marker?: boolean;
  record?: boolean;
  ref?: { configured: boolean; source: string } | null;
  describeThrows?: boolean;
  /** 冲突窗口里的并行写者（首次 llm-pi-ai mutate 前触发）。 */
  onFirstPiMutate?: (settings: FakeSettings, credentials: FakeCredentials) => void;
  /** 扫描窗口里的并行写者（首次 listRecords 前触发）—— routeChangedDuringScan。 */
  routeChangesDuringScan?: Json;
  /** 测试自定的精确布景（probe 同款闭包；在世界构造后、执行前应用）。 */
  customize?: (settings: FakeSettings, credentials: FakeCredentials) => void;
}

interface World {
  settings: FakeSettings;
  credentials: FakeCredentials;
  logger: Logger & { lines: string[] };
  results: Array<{ text: string; outcome?: string }>;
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
  if (options.ref !== undefined && options.ref !== null) credentials.refs.set('OPENROUTER_API_KEY', { ...options.ref });
  settings.describeThrows = options.describeThrows === true;
  if (options.onFirstPiMutate !== undefined) {
    settings.onMutate = (ns, call) => {
      if (ns === 'llm-pi-ai' && call === 1) options.onFirstPiMutate!(settings, credentials);
    };
  }
  if (options.routeChangesDuringScan !== undefined) {
    credentials.onListRecords = () => {
      const section = settings.user.get('llm-pi-ai') ?? {};
      const current = (section.providers as Json) ?? {};
      current[CATALOG_ID] = deepClone(options.routeChangesDuringScan!);
      settings.user.set('llm-pi-ai', { ...section, providers: current });
      settings.revision.set('llm-pi-ai', (settings.revision.get('llm-pi-ai') ?? 0) + 1);
    };
  }
  options.customize?.(settings, credentials);
  const logger = recordingLogger();
  const results: Array<{ text: string; outcome?: string }> = [];
  const deps = {
    credentials,
    settings,
    enabler: new LoginProfileEnabler({ settings, logger }),
    pushResult: (text: string, outcome?: 'success' | 'error' | 'warning') =>
      results.push({ text, ...(outcome === undefined ? {} : { outcome }) }),
    logger,
  };
  return {
    settings,
    credentials,
    logger,
    results,
    run: (rowId?: string) => runLogout(deps, rowId ?? ROW_ID),
  };
}

function assertUserSurroundingsUnchanged(w: World): void {
  const providers = w.settings.user.get('llm-pi-ai')!.providers as Json;
  assert.deepEqual(providers.demo, SIBLING_PROFILE, 'sibling profile 逐字不变');
  const dshBuild = w.settings.user.get('dsh-build')!;
  assert.equal(dshBuild.language, 'zh', '用户自己的 dsh-build 设置不被波及');
}


test('L7 F2 settingsReadFailsWithReference：settings 读失败 → 零删除，明确告知状态不可确认', async () => {
  // 实际 profile 已带 apiKeyEnv（路由读引用、record 被遮蔽）；settings 读失败
  // 修复前被降级成「没有 profile」→ record 被误判为登出目标并删除。
  const w = makeWorld({
    profileSection: { apiKeyEnv: 'OPENROUTER_API_KEY' },
    marker: true,
    record: true,
    ref: { configured: true, source: 'file' },
    describeThrows: true,
  });
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [], '读失败 → 零删除（修复前删掉被遮蔽的 record）');
  assert.deepEqual(w.credentials.unsetCalls, []);
  assert.equal(w.settings.mutateCalls.length, 0, '零 settings 写入');
  assert.equal(w.credentials.records.get(RECORD_KEY), true, 'record 原样保留（用户没登出，备用凭据不得丢）');
  assert.equal(w.results.length, 1);
  assert.equal(w.results[0]!.text, t('logout.record.state_unverifiable'), '明确告知状态不可确认（不是中性「没有该凭据」）');
  assert.equal(w.results[0]!.outcome, 'warning');
});


test('L7 F2 routeChangedDuringScan：扫描期间 profile 改成引用路由 → 写前复验拦下，零删除', async () => {
  const w = makeWorld({
    profileSection: {},
    marker: true,
    record: true,
    routeChangesDuringScan: { apiKeyEnv: 'REF', displayName: 'USER CHANGED ROUTE' },
  });
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [], '写前复验：路由已改读引用 → 拒绝这次过期删除');
  assert.deepEqual(w.credentials.unsetCalls, []);
  assert.equal(w.credentials.records.get(RECORD_KEY), true);
  assert.deepEqual(
    (w.settings.user.get('llm-pi-ai')!.providers as Json)[CATALOG_ID],
    { apiKeyEnv: 'REF', displayName: 'USER CHANGED ROUTE' },
    '用户的改写逐字保留',
  );
  assert.equal(w.results[0]!.text, t('logout.record.route_changed'), '要求刷新列表，不凭旧行身份猜凭据种类');
  assert.equal(w.results[0]!.outcome, 'warning');
});


test('L7 F3 markerLostDuringProfileConflict：冲突窗口里归属标记被撤 → profile 必须存活、不报成功', async () => {
  const w = makeWorld({
    profileSection: {},
    marker: true,
    record: true,
    onFirstPiMutate: (settings) => {
      // 并行写者：撤掉归属标记，同时推进两个 namespace 的 revision（probe 同款）。
      const login = (settings.user.get('dsh-build')!.login as Json).autoProfiles as Json;
      delete login[CATALOG_ID];
      settings.revision.set('dsh-build', (settings.revision.get('dsh-build') ?? 0) + 1);
      settings.revision.set('llm-pi-ai', (settings.revision.get('llm-pi-ai') ?? 0) + 1);
    },
  });
  w.settings.mutatePlan.set('llm-pi-ai', [CONFLICT]);
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [RECORD_KEY], '凭据照删');
  const piCalls = w.settings.mutateCalls.filter((call) => call.ns === 'llm-pi-ai');
  assert.equal(piCalls.length, 1, 'profile 那一笔冲突后零重放（重放前归属+内容都复检）');
  assert.deepEqual(
    (w.settings.user.get('llm-pi-ai')!.providers as Json)[CATALOG_ID],
    {},
    '唯一归属凭据已失效 → profile 空段必须存活（修复前会被继续回收）',
  );
  const buildCalls = w.settings.mutateCalls.filter((call) => call.ns === 'dsh-build');
  assert.equal(buildCalls.length, 1, 'marker 那一笔按自己的 guard 走（冲突后零重放）');
  assert.equal(
    ((w.settings.user.get('dsh-build')!.login as Json).autoProfiles as Json)[CATALOG_ID],
    undefined,
    '用户已撤的标记不被写回',
  );
  assertUserSurroundingsUnchanged(w);
  assert.equal(w.results.length, 1);
  assert.equal(w.results[0]!.text, t('logout.record.reclaim_stopped'), '按实际结果呈现：回收已停止');
  assert.notEqual(w.results[0]!.outcome, 'success', '不得报 removed_reclaimed/success');
});


test('L7 F4 referenceChangedDuringUnset：unset 窗口里绑定换到 NEW → 路由仍可用，不报已登出', async () => {
  const w = makeWorld({
    profileSection: { apiKeyEnv: 'OLD' },
    record: false,
    customize: (settings, credentials) => {
      credentials.refs.set('OLD', { configured: true, source: 'file' });
      credentials.refs.set('NEW', { configured: true, source: 'file' });
      // 独立写者：unset(OLD) 的异步窗口里把路由的绑定改到 NEW（probe 同款）。
      credentials.unset = async (ref) => {
        credentials.unsetCalls.push(ref);
        credentials.refs.delete(ref);
        const section = settings.user.get('llm-pi-ai') ?? {};
        const providers = (section.providers as Json) ?? {};
        providers[CATALOG_ID] = { apiKeyEnv: 'NEW' };
        settings.user.set('llm-pi-ai', { ...section, providers });
        settings.revision.set('llm-pi-ai', (settings.revision.get('llm-pi-ai') ?? 0) + 1);
      };
    },
  });
  await w.run();
  assert.deepEqual(w.credentials.unsetCalls, ['OLD'], '旧引用确实被 unset');
  assert.equal(w.results.length, 1);
  assert.equal(
    w.results[0]!.text,
    t('logout.ref.binding_changed', { ref: 'OLD' }),
    '绑定已变化：如实呈现，绝不沿用「该路由已登出」',
  );
  assert.notEqual(w.results[0]!.text, t('logout.ref.removed', { ref: 'OLD' }), '不得报已登出');
  assert.equal(w.results[0]!.outcome, undefined, '中性（NEW 仍 configured，路由仍可用）');
});

test('L7 F4 recordReappearsDuringReclaim：回收期间 record 被写回 → 重新确认后如实呈现，不报成功', async () => {
  const w = makeWorld({
    profileSection: {},
    marker: true,
    record: true,
    onFirstPiMutate: (_settings, credentials) => {
      // 独立写者在回收窗口把 record 写回（probe 同款）。
      credentials.records.set(RECORD_KEY, true);
    },
  });
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [RECORD_KEY], '删除被尝试过');
  assert.equal(w.credentials.records.get(RECORD_KEY), true, 'record 确实又被写回');
  assert.equal(w.results.length, 1);
  assert.equal(w.results[0]!.text, t('logout.record.reappeared'), '按事后状态呈现：路由并未保持登出');
  assert.equal(w.results[0]!.outcome, 'warning', '不得沿用删除前的判定报 success');
  assert.notEqual(w.results[0]!.text, t('logout.record.removed_reclaimed'));
});


test('F2 listRecords 读失败：零删除、明确告知状态不可确认，不静默成空列表/中性 target_gone', async () => {
  const w = makeWorld({
    profileSection: {},
    marker: true,
    record: true,
    customize: (_settings, credentials) => {
      credentials.listRecords = async () => {
        throw new Error('synthetic record store unavailable');
      };
    },
  });
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [], '读失败 → 零删除');
  assert.deepEqual(w.credentials.unsetCalls, []);
  assert.equal(w.settings.mutateCalls.length, 0, '零 settings 写入');
  assert.equal(w.credentials.records.get(RECORD_KEY), true, 'record 原样保留');
  assert.equal(w.results.length, 1);
  assert.equal(w.results[0]!.text, t('logout.record.state_unverifiable'), '不是中性「目标已不存在」');
  assert.equal(w.results[0]!.outcome, 'warning');
});

test('F2 列表面：目标状态读不可确认 → 一行中性 command_result，不开空列表', () => {
  const event = buildLogoutUnreadableEvent();
  assert.equal(event.kind, 'command_result', '不开 listing 帧（静默空列表 = 「没有已登录目标」的假话）');
  const payload = event.payload as { text: string };
  assert.equal(payload.text, t('logout.list.unreadable'));
});


test('窗口无并发变化：正常分支①回收照旧（guards 不误伤）', async () => {
  const w = makeWorld({ profileSection: {}, marker: true, record: true });
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [RECORD_KEY]);
  assert.deepEqual(
    w.settings.mutateCalls.map((call) => ({ ns: call.ns })),
    [{ ns: 'llm-pi-ai' }, { ns: 'dsh-build' }],
    'profile 与标记两笔 unset 照常',
  );
  assert.equal(w.results[0]!.text, t('logout.record.removed_reclaimed'));
  assert.equal(w.results[0]!.outcome, 'success');
});


test('L9 N3 referencePreflightSettingsFails：执行前的读取失败 → 「状态不可确认」，不是 target_gone', async () => {
  // 扫描全程可读（profile 带 apiKeyEnv、引用 configured、备用 record 在）；
  // settings describe 时序：#1 扫描 profile 段、#2 扫描官方 ref、#3 引用臂
  // 执行前的引用名预读——失败精确落在 #3（修复前被降级成「无绑定」→
  // target_gone）。
  const w = makeWorld({
    profileSection: { apiKeyEnv: 'OPENROUTER_API_KEY' },
    marker: false,
    record: true,
    ref: { configured: true, source: 'file' },
  });
  let describeCalls = 0;
  w.settings.describeThrows = () => {
    describeCalls += 1;
    return describeCalls === 3;
  };
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [], '被 apiKeyEnv 遮蔽的备用 record 原样保留');
  assert.deepEqual(w.credentials.unsetCalls, []);
  assert.equal(w.settings.mutateCalls.length, 0, '零 settings 写入');
  assert.equal(w.credentials.records.get(RECORD_KEY), true, '零删除：状态不可确认时不动任何凭据');
  assert.equal(w.results.length, 1);
  assert.equal(w.results[0]!.text, t('logout.record.state_unverifiable'), '「状态不可确认」而非「目标已不存在」');
  assert.equal(w.results[0]!.outcome, 'warning');
  assert.notEqual(w.results[0]!.text, t('logout.target_gone'));
});

test('L9 N3 partialRefDescribeFails：扫描期 describe(ref) 抛错 → 状态不可确认，行不被静默丢成 target_gone', async () => {
  const w = makeWorld({
    profileSection: { apiKeyEnv: 'OPENROUTER_API_KEY' },
    marker: false,
    record: true,
    ref: { configured: true, source: 'file' },
    customize: (_settings, credentials) => {
      credentials.describe = async () => {
        throw new Error('synthetic credential describe failure');
      };
    },
  });
  await w.run();
  assert.deepEqual(w.credentials.deleteCalls, [], '零删除');
  assert.deepEqual(w.credentials.unsetCalls, []);
  assert.equal(w.credentials.records.get(RECORD_KEY), true);
  assert.equal(w.results.length, 1);
  assert.equal(w.results[0]!.text, t('logout.record.state_unverifiable'), '引用真实存在只是读不到：状态不可确认');
  assert.equal(w.results[0]!.outcome, 'warning');
  assert.notEqual(w.results[0]!.text, t('logout.target_gone'), '不得报「该登出目标当前已不存在」');
});


test('L9 N4 changedBindingEmptyOldBackfills：换绑 + 新绑定为空 → 已登出成立，旧引用补位只作附加说明', async () => {
  const w = makeWorld({
    profileSection: { apiKeyEnv: 'OLD' },
    record: false,
    customize: (settings, credentials) => {
      credentials.refs.set('OLD', { configured: true, source: 'file' });
      // probe 同款窗口：unset(OLD) 成功的同时，.env 层把 OLD 补回
      //（configured true/project-env），且路由的 apiKeyEnv 换绑到 NEW；
      // NEW 明确 configured=false（不在 refs 里）。
      credentials.unset = async (ref) => {
        credentials.unsetCalls.push(ref);
        credentials.refs.set(ref, { configured: true, source: 'project-env' });
        const section = settings.user.get('llm-pi-ai') ?? {};
        const providers = (section.providers as Json) ?? {};
        providers[CATALOG_ID] = { apiKeyEnv: 'NEW' };
        settings.user.set('llm-pi-ai', { ...section, providers });
        settings.revision.set('llm-pi-ai', (settings.revision.get('llm-pi-ai') ?? 0) + 1);
      };
    },
  });
  await w.run();
  assert.deepEqual(w.credentials.unsetCalls, ['OLD'], '旧引用确实被 unset');
  assert.equal(w.credentials.refs.get('NEW'), undefined, '新引用保持明确无凭据');
  assert.equal(w.results.length, 1);
  assert.equal(
    w.results[0]!.text,
    t('logout.ref.rebound_removed', { ref: 'OLD', source: 'project-env' }),
    '最终判定按新绑定（空 → 已登出成立）；旧引用的外部补位只作附加说明（修复前报「未视为已登出」）',
  );
  assert.equal(w.results[0]!.outcome, 'success', '新绑定为空是事后确读的事实：可称已登出');
});
