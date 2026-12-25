/**
 * （新反例 ）：profile 冲突重放的内容取证三态。
 *
 * `profileRewriteConflictContentReadFails`（数据损失）：unset 冲突
 *   重放前的**内容取证读失败**绝不得当成「section 缺席」放行。修复前
 *   guard 读失败 → 视为 bare → 借随后恢复读取到的新 revision 重放
 *   unset → 把用户改写的非空 profile 整格删除，还报 removed_reclaimed/
 *   success。修复后：重放取证（marker + 内容 + revision）必须出自**同一轮
 *   可读的 describe**，任一读失败 → profile 那一笔零提交，按实际结果如实
 *   呈现（warning，绝不 success）。
 * - 配对对照 `profileRewriteConflictReadableControl`：同样的改写 + 冲突，
 *   只是内容读取可读 → guard 正确拒绝重放，用户字段逐字保留，报
 *   「已保留你的修改」。
 *
 * 假 settings/credentials 语义复刻同 logout-guards.test.ts（宿主 dsh-settings
 * 的 base 层 + unset 继承回退、revision 冲突判据）；内容取证读不出用「冲突
 * 后 2 次 describe 里 llm-pi-ai descriptor 不可得、随后恢复」表达——该窗口
 * 与实现内归属/内容各读几次无关，语义上就是「重放取证那一轮拿不到可读的
 * 内容 descriptor」。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Logger } from '@deepseek-ai/cordis';

import { setUiLocale, t } from '../src/i18n.js';
import { loginRowId } from '../src/login.js';
import { LoginProfileEnabler } from '../src/login-profile.js';
import type { LoginProfileSettingsSeam } from '../src/login-profile.js';
import { runLogout } from '../src/login-logout.js';
import type { LogoutCredentialsSeam, LogoutSettingsSeam } from '../src/login-logout.js';

setUiLocale('zh');

const CATALOG_ID = 'openrouter';
const RECORD_KEY = 'llm-pi-ai/openrouter';
/** record 行与引用行的统一行身份（两表共用 loginRowId；对同一 provider 互斥出现）。 */
const ROW_ID = loginRowId({ provider: CATALOG_ID, source: 'llm-pi-ai', refOrKey: CATALOG_ID });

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
  onMutate: ((ns: string, call: number) => void) | null = null;
  mutateCalls: MutateCall[] = [];
  /**
   * 场景：>0 时接下来的 describe() 里 `llm-pi-ai` descriptor **不可得**
   * （内容取证读不出，同一失败族：读失败在该窗口内表现为拿不到可读的
   * descriptor），随后恢复——revision 读取恢复，复刻 probe 的「内容读取
   * 抛错、revision 读取恢复」窗口。
   */
  hidePiAiDescribes = 0;

  describe() {
    const hide = this.hidePiAiDescribes > 0;
    if (hide) this.hidePiAiDescribes -= 1;
    const namespaces = new Set<string>([...this.revision.keys(), ...this.user.keys(), ...this.base.keys()]);
    return [...namespaces]
      .filter((ns) => !(hide && ns === 'llm-pi-ai'))
      .map((ns) => ({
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
    if (expectedRevision !== undefined && (this.revision.get(ns) ?? 0) !== expectedRevision) {
      throw Object.assign(new Error('probe: settings changed elsewhere'), { code: 'SETTINGS_CONFLICT' });
    }
    const section = this.user.get(ns) ?? {};
    for (const op of ops) {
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
    this.user.set(ns, section);
    this.revision.set(ns, (this.revision.get(ns) ?? 0) + 1);
  }
}

class FakeCredentials implements LogoutCredentialsSeam {
  records = new Map<string, boolean>();

  async listRecords(): Promise<readonly { key: string }[]> {
    return [...this.records.keys()].map((key) => ({ key }));
  }

  async describeRecord(key: string): Promise<{ configured: boolean }> {
    return { configured: this.records.get(key) === true };
  }

  async describe(ref: string): Promise<{ configured: boolean; source?: string; writable: boolean }> {
    void ref;
    return { configured: false, writable: true };
  }

  async deleteRecord(key: string): Promise<void> {
    this.records.delete(key);
  }

  async unset(ref: string): Promise<void> {
    void ref;
  }
}

function recordingLogger(): Logger & { lines: string[] } {
  const lines: string[] = [];
  const push = (message: string) => lines.push(message);
  return { lines, info: push, warn: push, error: push, debug: push } as never;
}

/** 用户手写的 sibling 面（断言「逐字不变」的基准）。 */
const SIBLING_PROFILE: Json = { displayName: '我的 Demo', compat: { reasoning: true } };
/** 测试用的用户改写内容（两个用户字段都必须存活）。 */
const USER_REWRITE: Json = { displayName: 'USER MUST SURVIVE', compat: { reasoning: false } };
const USER_DSH_BUILD: Json = { language: 'zh', display: { preset: 'verbose' } };

interface World {
  settings: FakeSettings;
  credentials: FakeCredentials;
  logger: Logger & { lines: string[] };
  results: Array<{ text: string; outcome?: string }>;
  run(): Promise<void>;
}

/**
 * 局面世界：profile 是我们写的 `{}`、标记在、record 在。`armContentReadFail`
 * = 首次 llm-pi-ai mutate（冲突点）之后，接下来 **2 次** settings describe 里
 * `llm-pi-ai` descriptor 不可得、随后恢复——精确复刻 probe「重放窗口的
 * 内容取证读失败、revision 读取恢复」的时序（2 次窗口 = 归属读 + 内容读；
 * 修复前归属/内容是两次独立 describe，修复后是同一轮取证）。
 */
function makeWorld(armContentReadFail: boolean): World {
  const settings = new FakeSettings();
  const providers: Json = { demo: deepClone(SIBLING_PROFILE), [CATALOG_ID]: {} };
  settings.revision.set('llm-pi-ai', 1);
  settings.user.set('llm-pi-ai', { providers });
  settings.base.set('llm-pi-ai', { providers: { demo: { models: { default: 'demo-3.0-flash' } } } });
  settings.revision.set('dsh-build', 1);
  settings.user.set('dsh-build', { ...deepClone(USER_DSH_BUILD), login: { autoProfiles: { [CATALOG_ID]: true } } });
  settings.onMutate = (ns, call) => {
    if (ns !== 'llm-pi-ai' || call !== 1) return;
    // 并行写者：把同 id profile 改写成用户内容并推走 revision（触发 SETTINGS_CONFLICT）。
    const section = settings.user.get('llm-pi-ai') ?? {};
    const current = (section.providers as Json) ?? {};
    current[CATALOG_ID] = deepClone(USER_REWRITE);
    settings.user.set('llm-pi-ai', { ...section, providers: current });
    settings.revision.set('llm-pi-ai', (settings.revision.get('llm-pi-ai') ?? 0) + 1);
    if (armContentReadFail) settings.hidePiAiDescribes = 2;
  };
  const credentials = new FakeCredentials();
  credentials.records.set(RECORD_KEY, true);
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
    run: () => runLogout(deps, ROW_ID),
  };
}

test('L9 N1 profileRewriteConflictContentReadFails：重放内容取证读失败 → profile 那一笔零提交，用户字段逐字存活，不报 success', async () => {
  const w = makeWorld(true);
  await w.run();
  assert.deepEqual(w.credentials.records.has(RECORD_KEY), false, '前置：record 删除本身成功');
  const piCalls = w.settings.mutateCalls.filter((call) => call.ns === 'llm-pi-ai');
  assert.equal(piCalls.length, 1, 'profile 那一笔冲突后零提交（读失败 → 拒绝，不重放）');
  assert.deepEqual(
    (w.settings.user.get('llm-pi-ai')!.providers as Json)[CATALOG_ID],
    USER_REWRITE,
    '用户的两个字段（displayName/compat）逐字存活（修复前被重放 unset 整格删除）',
  );
  assert.deepEqual(
    (w.settings.user.get('llm-pi-ai')!.providers as Json).demo,
    SIBLING_PROFILE,
    'sibling profile 不被波及',
  );
  assert.equal(w.settings.user.get('dsh-build')!.language, 'zh', '用户自己的 dsh-build 设置不被波及');
  assert.equal(
    ((w.settings.user.get('dsh-build')!.login as Json).autoProfiles as Json)[CATALOG_ID],
    undefined,
    '标记是我们写的，照清',
  );
  assert.equal(w.results.length, 1);
  assert.equal(
    w.results[0]!.text,
    t('logout.record.reclaim_unconfirmed'),
    '按实际结果如实呈现：状态不可确认（修复前谎报「已一并移除」）',
  );
  assert.notEqual(w.results[0]!.outcome, 'success', '不得报 success');
  assert.notEqual(w.results[0]!.text, t('logout.record.removed_reclaimed'), '不得报 removed_reclaimed');
});

test('L9 N1 配对对照 profileRewriteConflictReadableControl：内容读取可读 → guard 拒绝重放，报「已保留你的修改」', async () => {
  const w = makeWorld(false);
  await w.run();
  const piCalls = w.settings.mutateCalls.filter((call) => call.ns === 'llm-pi-ai');
  assert.equal(piCalls.length, 1, 'profile 那一笔冲突后零提交（内容复检不过）');
  assert.deepEqual(
    (w.settings.user.get('llm-pi-ai')!.providers as Json)[CATALOG_ID],
    USER_REWRITE,
    '用户字段逐字保留',
  );
  assert.equal(w.results.length, 1);
  assert.equal(w.results[0]!.text, t('logout.record.removed_kept'), '配对对照：可读时正确报「已保留你的修改」');
  assert.equal(w.results[0]!.outcome, undefined, '中性（不得报 success）');
});
