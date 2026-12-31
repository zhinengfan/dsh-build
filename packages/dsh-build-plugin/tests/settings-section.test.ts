/**
 * Host 设置缝契约钉子（`dsh-build` namespace 的注册面与 分层载体；
 * 判据按当前宿主 pin（`0.4.0-rc.2`，唯一权威见 docs/Reference/01-source-ledger.md）
 * 的 `SettingsForms` 缝；契约 owner 见
 * `docs/Reference/settings.md`）。
 *
 * 纯测试切片：零产品代码改动。本套件把「Host 半侧既有契约」钉成回归防线——
 * 两侧都是真实实现，只有装配胶水是假体：
 * - 宿主侧：真实装机 `@deepseek-ai/dsh-settings`（`0.4.0-rc.2`）的
 *   `SettingsForms`（volatile 投影 volatileForm、value/base/user 三层、
 *   revision 台账、SETTINGS_CONFLICT 守卫、settings/document-updated 事件
 *   全部是真代码）；
 * - 插件侧：真实 `Config`（src/index.ts 的设置声明）、`UserSettingsLayer`、
 *   `watchUserSettings`、`liveSettingsOf`；
 * - 假体只有一个：`configEditor` + 活跃 profile patch 的最小装配模型
 *   （真 configEditor 的 edit/configuration/entries 语义按其实文镜像——
 *   dsh-config-editor/lib/index.js，含「edit 的 change(raw, inherited)」
 *   与「persist 前全 schema 重解析」两条）。
 *
 * 判据 → 测试：
 * 1. 只注册单一 `dsh-build` 条目（组合 row id === 代码常量 === describe 键）；
 * 2. volatile 投影（表单 schema 恰含声明为 volatile 的字段）；
 * 3. composition base 生效（base/value/live ref 三处可见）；
 * 4. user set/unset（写进活跃 profile patch + 热提交 + unset 回退组合层）；
 * 5. watch（settings/document-updated 按条目过滤）；
 * 6. 非法写拒绝（expectedRevision 守卫 SETTINGS_CONFLICT / 非 volatile 路径 /
 *    全 schema 重解析拒非法值 / 未知条目）。
 *
 * 与既有三件测试的分工（无等价物才建）：phase2-settings 测插件
 * 内部 ConfigStore 三层；settings-contract -② / settings-startup 用 mock
 * 宿主测 TUI 处理端与 UserSettingsLayer 的调用形状；本套件钉的是宿主缝本身。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { parse } from 'yaml';
import { resolveConfig } from '@deepseek-ai/cordis';
import { Context, type Logger } from '@deepseek-ai/cordis';
import { SettingsForms } from '@deepseek-ai/dsh-settings';
import type { SettingsDescriptor, SettingsPathOp } from '@deepseek-ai/dsh-settings';
import z from '@deepseek-ai/schemastery';

import { Config } from '../src/index.js';
import { describeProfile, type ProfileForm } from '../src/config/profile-settings.js';
import { saveProfileSettings } from '../src/actions/config.js';
import { ThinkingSetting } from '../src/config/thinking-setting.js';
import {
  SETTINGS_NS,
  UserSettingsLayer,
  liveSettingsOf,
  watchUserSettings,
} from '../src/config/user-settings.js';
import type { PluginConfig } from '../src/types.js';


interface EntryModel {
  entry: {
    id: string;
    options: { id: string; name: string; config: Record<string, unknown> };
    fiber: {
      uid: number;
      state: number;
      runtime: { Config: unknown };
      ctx: Record<string, unknown>;
      effectiveConfig: Record<string, unknown>;
    };
  };
  base: Record<string, unknown>;
  patch: Record<string, unknown>;
}

/** Host mergeLayers 的测试等形（与 phase2-settings 的 deepMerge 同族先例）。 */
function mergeLayerClone(
  under: Record<string, unknown>,
  over: Record<string, unknown>,
): Record<string, unknown> {
  const out: Record<string, unknown> = { ...under };
  for (const [key, value] of Object.entries(over)) {
    const prev = out[key];
    out[key] =
      value !== null && typeof value === 'object' && !Array.isArray(value) &&
      prev !== null && typeof prev === 'object' && !Array.isArray(prev)
        ? mergeLayerClone(prev as Record<string, unknown>, value as Record<string, unknown>)
        : value;
  }
  return out;
}

function loggerStub(): Logger {
  return { info: () => {}, warn: () => {}, error: () => {}, debug: () => {} } as unknown as Logger;
}

interface Harness {
  forms: SettingsForms;
  ctx: Context;
  /** 插件侧 config（Loader 会解析出的 volatile 活引用等形：`.get()` 现读）。 */
  config: PluginConfig;
  layer: UserSettingsLayer;
  logger: Logger;
  /** 活跃 profile patch 的当前内容（真宿主里是被原子写盘的那份 raw config）。 */
  patch(ns?: string): Record<string, unknown>;
  /** 事件总线派发侧（生产里是宿主 Context.emit；测试驱动直接事件腿用）。 */
  emit(event: string, ...args: unknown[]): void;
  /** 宿主发出的 settings/document-updated 事件（裸宿主视角，未过滤）。 */
  events: Array<{ ns: string; revision: number }>;
}

function makeHarness(
  options: {
    compositionBase?: Record<string, unknown>;
    initialPatch?: Record<string, unknown>;
    /** 加一条异插件条目（watch 过滤与「只注册单一条目」负例用）。 */
    withForeignEntry?: boolean;
  } = {},
): Harness {
  const logger = loggerStub();
  // 一条事件总线假体：宿主 emit 派发、ctx.on 订阅（真实宿主里是 Cordis 总线）。
  const listeners = new Map<string, Set<(...args: unknown[]) => void>>();
  const on = (event: string, fn: (...args: unknown[]) => void): (() => boolean) => {
    let set = listeners.get(event);
    if (set === undefined) {
      set = new Set();
      listeners.set(event, set);
    }
    set.add(fn);
    return () => {
      set.delete(fn);
      return true;
    };
  };
  const emit = (event: string, ...args: unknown[]): void => {
    for (const fn of listeners.get(event) ?? []) fn(...args);
  };

  // 条目模型：composition base（bundle patch 的 config）+ 活跃 profile patch。
  const models: EntryModel[] = [];
  const resolveLive = (model: EntryModel): void => {
    // Loader 等形：row config = base ⊕ patch（顶层深合并），活值 = 全 schema
    // 重解析（真实宿主里 volatile 字段再被包成 Volatile 活引用；plainConfig
    // 对 plain 值与 ref 的投影结果相同，plain 值即可）。
    model.entry.options.config = mergeLayerClone(structuredClone(model.base), structuredClone(model.patch));
    model.entry.fiber.effectiveConfig = resolveConfig(
      model.entry.fiber.runtime as never,
      model.entry.options.config,
    ) as Record<string, unknown>;
  };
  const mainModel: EntryModel = {
    entry: {
      id: SETTINGS_NS,
      options: { id: SETTINGS_NS, name: '@dsh-build/tui', config: {} },
      fiber: { uid: 1, state: 2, runtime: { Config }, ctx: {}, effectiveConfig: {} },
    },
    base: structuredClone(options.compositionBase ?? {}),
    patch: structuredClone(options.initialPatch ?? {}),
  };
  models.push(mainModel);
  if (options.withForeignEntry === true) {
    const foreignSchema = z.object({ flag: z.boolean().volatile() });
    models.push({
      entry: {
        id: 'other-plugin',
        options: { id: 'other-plugin', name: '@other/plugin', config: {} },
        fiber: { uid: 2, state: 2, runtime: { Config: foreignSchema }, ctx: {}, effectiveConfig: {} },
      },
      base: {},
      patch: {},
    });
  }
  for (const model of models) resolveLive(model);

  // dsh-config-editor 实文的装配面（configuration/entries/edit 语义镜像）。
  const configEditor = {
    documentPath: '/nonexistent/card-s4.profile.patch.yml',
    entries: () => models.map((model) => model.entry),
    configuration: () =>
      models.map((model) => ({
        entry: model.entry,
        inherited: structuredClone(model.base),
        override: structuredClone(model.patch),
      })),
    edit: async (
      target: EntryModel['entry'],
      change: (raw: Record<string, unknown>, inherited: Record<string, unknown>) => Record<string, unknown>,
    ): Promise<void> => {
      const model = models.find((candidate) => candidate.entry === target);
      if (model === undefined || model.entry.fiber.state !== 2) {
        throw new Error('Configuration entry is no longer available');
      }
      const next = change(structuredClone(model.entry.options.config), structuredClone(model.base));
      // 真实 configEditor.edit 在持久化前对整份 config 做全 schema 重解析
      // （非法值 → ValidationError → edit 拒绝）。
      resolveConfig(model.entry.fiber.runtime as never, next);
      model.patch = next;
      resolveLive(model);
    },
  };

  const ownerContext = {
    reflect: { provide: () => undefined },
    effect: (callback: () => unknown): void => {
      callback();
    },
    on,
    emit,
    fiber: { state: 2 },
    logger,
    // loader.await 永不结算 → importLegacyDocument 不运行（不改盘）。
    [Context.root]: { loader: { await: (): Promise<void> => new Promise<void>(() => {}) } },
    profileContext: {
      home: '/nonexistent',
      dir: '/nonexistent',
      name: 'card-s4-harness',
      patchPath: '/nonexistent/card-s4.profile.patch.yml',
    },
    configEditor,
    get: () => undefined,
  } as unknown as Context;
  const forms = new SettingsForms(ownerContext);

  // 插件侧 config：Loader 等形的 volatile 活引用（`.get()` 现读活值）。
  // 注意：resolveConfig（schemastery volatile 协议）物化出的宿主活值本身就是
  // 带 cosmokit volatile 协议的引用对象——真 Loader 里插件 config 上的字段是
  // 再包一层的 Volatile；这里等形地再包一层并在读取时解包宿主引用。
  const ref = (key: string): { get: () => unknown } => ({
    get: () => {
      const value: unknown = mainModel.entry.fiber.effectiveConfig[key];
      if (value !== null && typeof value === 'object' && typeof (value as { get?: unknown }).get === 'function') {
        return (value as { get: () => unknown }).get();
      }
      return value;
    },
  });
  const config = {
    sessionList: ref('sessionList'),
    showTool: ref('showTool'),
    showThinking: ref('showThinking'),
    thinkingCollapsed: ref('thinkingCollapsed'),
    showTurn: ref('showTurn'),
    showStep: ref('showStep'),
    showTimeline: ref('showTimeline'),
    display: ref('display'),
    status: ref('status'),
    language: ref('language'),
    startupMode: ref('startupMode'),
    sessionStartup: ref('sessionStartup'),
    jobOutputThrottle: ref('jobOutputThrottle'),
    login: ref('login'),
  } as unknown as PluginConfig;

  const ctx = { settings: forms, on, get: () => undefined } as unknown as Context;
  const events: Array<{ ns: string; revision: number }> = [];
  on('settings/document-updated', (...args: unknown[]) => {
    events.push({ ns: String(args[0]), revision: Number(args[1]) });
  });

  return {
    forms,
    ctx,
    config,
    layer: new UserSettingsLayer(ctx, config, logger),
    logger,
    patch: (ns = SETTINGS_NS) => {
      const model = models.find((candidate) => candidate.entry.id === ns);
      assert.ok(model !== undefined, `no model for ${ns}`);
      return model.patch;
    },
    emit,
    events,
  };
}

/** 单一 `dsh-build` 描述符（每个测试都顺手再验「只注册一个条目」）。 */
function dshDescriptor(harness: Harness): SettingsDescriptor {
  const descriptors = harness.forms.describe();
  const own = descriptors.filter((descriptor) => String(descriptor.ns) === SETTINGS_NS);
  assert.equal(own.length, 1, 'exactly one dsh-build settings descriptor');
  return own[0]!;
}

test('public profile fields use the host form revision, reject stale edits and unset just the named field', async () => {
  const { forms, patch } = makeHarness({ withForeignEntry: true });
  const ctx = { get: (name: string) => name === 'settings' ? forms : { name: 'other-test' } } as unknown as Context;
  const form: ProfileForm<{ flag: boolean }> = { ns: 'other-plugin', fields: { flag: v => typeof v === 'boolean' } };
  const initial = describeProfile(ctx).entry(form);
  assert.equal(initial.revision, 0);
  const saved = await saveProfileSettings(ctx, form, initial, { flag: true });
  assert.equal(saved.status, 'saved');
  assert.equal(saved.effective, true);
  assert.deepEqual(patch(form.ns), { flag: true });
  const stale = await saveProfileSettings(ctx, form, initial, { flag: false });
  assert.equal(stale.status, 'conflict');
  assert.deepEqual(stale.current.user, { flag: true });
  const reset = await saveProfileSettings(ctx, form, saved.current, { flag: null });
  assert.equal(reset.status, 'saved');
  assert.deepEqual(patch(form.ns), {});
  assert.deepEqual(patch(), {});
});

function formKeys(descriptor: SettingsDescriptor): string[] {
  // 描述符 schema 是 schemastery 的 interred-refs JSON（{uid, refs}）：
  // 根节点 = refs[String(uid)]，其 dict 键名即表单字段（0.2.0-rc.2 实文形状）。
  const schema = descriptor.schema as {
    uid?: number | string;
    refs?: Record<string, { dict?: Record<string, unknown> }>;
    dict?: Record<string, unknown>;
  };
  const refs = schema.refs ?? {};
  const root = schema.uid !== undefined ? refs[String(schema.uid)] : undefined;
  return Object.keys(root?.dict ?? schema.dict ?? {}).sort();
}


test('host half registers exactly one dsh-build entry: row id === code constant === describe key', () => {
  assert.equal(SETTINGS_NS, 'dsh-build', '代码寻址常量');
  const pkg = JSON.parse(readFileSync(resolve('package.json'), 'utf8')) as { name: string };
  const patch = parse(readFileSync(resolve('cordis.patch.yml'), 'utf8')) as unknown;
  assert.ok(Array.isArray(patch), 'patch 文档是 row 序列');
  const rows: Array<Record<string, unknown>> = [];
  const collect = (input: unknown): void => {
    if (!Array.isArray(input)) return;
    for (const row of input) {
      if (row === null || typeof row !== 'object') continue;
      const record = row as Record<string, unknown>;
      rows.push(record);
      collect(record['insert']);
      collect(record['config']);
    }
  };
  collect(patch);
  const own = rows.filter((row) => row['id'] === SETTINGS_NS);
  assert.equal(own.length, 1, '组合里恰一个 dsh-build row（不重复注册）');
  assert.equal(own[0]!['name'], pkg.name, 'row name = 包名（裸包名 row）');

  const harness = makeHarness();
  const descriptors = harness.forms.describe();
  assert.equal(descriptors.length, 1, 'describe 恰投影出一个设置条目');
  assert.equal(String(descriptors[0]!.ns), SETTINGS_NS);
  assert.equal(descriptors[0]!.applies, 'live');
});


test('volatile projection: the form carries exactly the declared volatile fields, never composition-only keys', () => {
  const harness = makeHarness({
    initialPatch: { provider: 'hand-edited', model: 'hand-edited' },
  });
  const descriptor = dshDescriptor(harness);
  assert.deepEqual(formKeys(descriptor), [
    'display',
    'jobOutputThrottle',
    'language',
    'login',
    'presentEnabled',
    'sessionList',
    'sessionStartup',
    'showStep',
    'showThinking',
    'showTimeline',
    'showTool',
    'showTurn',
    'startupMode',
    'status',
    'theme',
    'thinkingCollapsed',
  ], 'volatile 字段恰形（含机器记账段 sessionList/login——投影面由宿主决定，呈现面由卡片决定）');
  // 手改 profile patch 里的非 volatile 键：投影三层都不见它们（绝不冒充可编辑）。
  for (const layer of [descriptor.value, descriptor.base, descriptor.user] as Record<string, unknown>[]) {
    assert.equal('provider' in layer, false, 'provider 不进表单');
    assert.equal('model' in layer, false, 'model 不进表单');
    assert.equal('batchDelayMs' in layer, false, 'batchDelayMs 不进表单');
  }
});


test('composition base is the live floor: visible in base, in value, and in the plugin live refs', () => {
  const harness = makeHarness({
    compositionBase: { display: { preset: 'verbose' }, language: 'en' },
  });
  const descriptor = dshDescriptor(harness);
  const base = descriptor.base as Record<string, unknown>;
  const value = descriptor.value as Record<string, unknown>;
  const user = descriptor.user as Record<string, unknown>;
  assert.equal(base.language, 'en', 'base 层携带组合值');
  assert.deepEqual((base.display as Record<string, unknown>).preset, 'verbose');
  assert.equal(value.language, 'en', '生效值 = 组合 base');
  assert.deepEqual(Object.keys(user), [], 'user 层为空');
  const live = liveSettingsOf(harness.config);
  assert.equal(live.language, 'en', '插件活引用读到组合 base（Loader 解析等形）');
  assert.equal((live.display as { preset?: string }).preset, 'verbose');

  // 反例：无组合 base 时回落 schema 缺省（该键无 default → 层为空）。
  const bare = makeHarness();
  const bareDescriptor = dshDescriptor(bare);
  assert.equal('language' in (bareDescriptor.value as Record<string, unknown>), false);
  assert.equal(liveSettingsOf(bare.config).language, undefined);
});


test('user set: layer.update persists into the active profile patch, hot-commits the live ref, and notifies', async () => {
  const harness = makeHarness({
    compositionBase: { language: 'en' },
  });
  const notified: Array<{ language: unknown; revision: number }> = [];
  const disposeWatch = watchUserSettings(harness.ctx, () => {
    notified.push({
      language: liveSettingsOf(harness.config).language,
      revision: dshDescriptor(harness).revision,
    });
  });

  await harness.layer.update({ language: 'zh' });

  assert.deepEqual(harness.patch(), { language: 'zh' }, 'user 层持久化进活跃 profile patch');
  const descriptor = dshDescriptor(harness);
  assert.deepEqual(descriptor.user as Record<string, unknown>, { language: 'zh' }, 'describe 的 user 层');
  assert.equal((descriptor.value as Record<string, unknown>).language, 'zh', '生效值收敛');
  assert.equal(liveSettingsOf(harness.config).language, 'zh', 'volatile 活引用热提交（无需重挂）');
  assert.deepEqual(
    harness.events.filter((event) => event.ns === SETTINGS_NS),
    [{ ns: SETTINGS_NS, revision: 0 }, { ns: SETTINGS_NS, revision: 1 }],
    '宿主在首读与每次写后发 document-updated（revision 单调）',
  );
  assert.deepEqual(
    notified,
    [{ language: 'en', revision: 0 }, { language: 'zh', revision: 1 }],
    'watch 按 document-updated 触发（首读通告也在内，值仍是 base——重算幂等，无值差门）',
  );
  disposeWatch();
});


test('user unset over a declared composition base restores the base value into the user layer', async () => {
  const harness = makeHarness({ compositionBase: { language: 'en' } });
  await harness.layer.update({ language: 'zh' });
  const ops: readonly SettingsPathOp[] = [{ op: 'unset', path: ['language'] }];
  await harness.layer.mutate(ops);
  assert.deepEqual(harness.patch(), { language: 'en' }, 'unset 回退组合层：user 层恢复 base 值');
  assert.equal((dshDescriptor(harness).value as Record<string, unknown>).language, 'en');
  assert.equal(liveSettingsOf(harness.config).language, 'en');
});

test('user unset without a composition base deletes the patch key outright (never null)', async () => {
  const harness = makeHarness();
  await harness.layer.update({ language: 'zh' });
  assert.deepEqual(harness.patch(), { language: 'zh' });
  await harness.layer.mutate([{ op: 'unset', path: ['language'] }]);
  assert.equal(Object.hasOwn(harness.patch(), 'language'), false, '恰删键');
  assert.equal('language' in (dshDescriptor(harness).value as Record<string, unknown>), false, '生效值回落缺省');
  assert.equal(liveSettingsOf(harness.config).language, undefined, '不是 null，是键消失');
});


test('watchUserSettings filters settings/document-updated to the dsh-build entry', async () => {
  const harness = makeHarness({ withForeignEntry: true });
  let fired = 0;
  const disposeWatch = watchUserSettings(harness.ctx, () => {
    fired += 1;
  });

  // 直接事件腿：别的 ns 不触发，本 ns 触发，disposer 后不再触发。
  harness.forms.describe(); // 先建立 revision 台账
  fired = 0;
  harness.emit('settings/document-updated', 'other-entry', 7);
  assert.equal(fired, 0, '非本条目一律忽略（lifecycle.ts 的「非本条目的更新一律忽略」）');
  harness.emit('settings/document-updated', SETTINGS_NS, 7);
  assert.equal(fired, 1, '本条目事件触发重算');
  disposeWatch();
  harness.emit('settings/document-updated', SETTINGS_NS, 8);
  assert.equal(fired, 1, 'disposer 后观察面静默');

  // 端到端腿（新装一只观察面）：真实宿主写两条目——只有 dsh-build 的写触发。
  fired = 0;
  const disposeEndToEnd = watchUserSettings(harness.ctx, () => {
    fired += 1;
  });
  await harness.forms.update('other-plugin', { flag: true });
  assert.equal(fired, 0, '异条目真实写不触发');
  await harness.forms.update(SETTINGS_NS, { language: 'zh' });
  assert.equal(fired, 1, '本条目真实写触发（宿主真实 emit）');
  disposeEndToEnd();
});

test('real host emits document-updated before settings.update resolves', async () => {
  const harness = makeHarness();
  let resolved = false;
  const order: string[] = [];
  const disposeWatch = watchUserSettings(harness.ctx, () => {
    order.push(resolved ? 'after-resolve' : 'before-resolve');
  });
  await harness.layer.update({ language: 'zh' });
  resolved = true;
  assert.ok(order.length > 0, 'the real write emitted at least one own-entry notification');
  assert.equal(
    order.at(-1),
    'before-resolve',
    'the host notification precedes the update promise resolution; a command must guard/reverify before pushing',
  );
  disposeWatch();
});

test('real host concurrent language update during a pending thinking write projects language, not thinking', async () => {
  const harness = makeHarness();
  let releaseThinking: (() => void) | undefined;
  const gated = {
    get: () => harness.layer.get(),
    readUserSection: () => harness.layer.readUserSection(),
    update: (_patch: object) => new Promise<void>((resolve) => {
      releaseThinking = () => {
        void harness.layer.update({ thinkingCollapsed: false }).then(resolve);
      };
    }),
  };
  const setting = new ThinkingSetting(gated, loggerStub());
  const state = { thinkingDefault: 'auto' as 'auto' | 'expanded' | 'collapsed', thinkingRevision: 0 };
  const projections: Array<{ language: unknown; thinking: string }> = [];
  const project = (): void => {
    state.thinkingDefault = setting.project();
    state.thinkingRevision = setting.currentRevision;
    projections.push({
      language: liveSettingsOf(harness.config).language,
      thinking: state.thinkingDefault,
    });
  };
  setting.setOnChange(project);
  const disposeWatch = watchUserSettings(harness.ctx, () => {
    setting.reconcile();
    project();
  });

  const pending = setting.request(false); // desired expanded = raw false
  await new Promise((resolve) => setTimeout(resolve, 0));
  // Real host write of a different field emits document-updated before update
  // resolves; the pending thinking value is not read into the projection.
  await harness.layer.update({ language: 'zh' });
  assert.deepEqual(projections.at(-1), { language: 'zh', thinking: 'auto' });
  releaseThinking!();
  await pending;
  assert.equal(setting.current, 'expanded');
  assert.equal(state.thinkingDefault, 'expanded');
  assert.deepEqual(projections.at(-1), { language: 'zh', thinking: 'expanded' });
  disposeWatch();
  setting.dispose();
});

test('host conflict refuses before writing even when the value already equals the target', async () => {
  const harness = makeHarness();
  await harness.layer.update({ thinkingCollapsed: false });
  const current = dshDescriptor(harness).revision;
  await assert.rejects(
    () => harness.forms.update(SETTINGS_NS, { thinkingCollapsed: false }, current - 1),
    (error: unknown) => (error as { code?: unknown }).code === 'SETTINGS_CONFLICT',
  );
  assert.deepEqual(harness.patch(), { thinkingCollapsed: false }, 'no write occurred; the pre-existing target remains');
  assert.equal(dshDescriptor(harness).revision, current, 'the failed conflict does not advance the entry revision');
});

// 判据 6：非法写拒绝

test('revision fence: a stale expectedRevision is refused with SETTINGS_CONFLICT and zero write', async () => {
  const harness = makeHarness();
  const initial = dshDescriptor(harness).revision;
  await harness.layer.update({ language: 'zh' });
  const stale = initial;
  await assert.rejects(
    () => harness.forms.update(SETTINGS_NS, { language: 'en' }, stale),
    (error: unknown) => {
      assert.ok(error instanceof Error);
      assert.equal((error as { code?: string }).code, 'SETTINGS_CONFLICT');
      assert.equal(error.name, 'SettingsConflictError');
      assert.equal((error as { expected?: number }).expected, stale);
      assert.equal((error as { actual?: number }).actual, stale + 1);
      return true;
    },
    'expectedRevision 守卫拒写（真 SettingsConflictError 形状）',
  );
  assert.deepEqual(harness.patch(), { language: 'zh' }, '拒写零落盘（无静默覆盖）');
});

test('non-volatile paths are refused by the host seam', async () => {
  const harness = makeHarness({ initialPatch: { batchDelayMs: 16 } });
  await assert.rejects(
    () => harness.forms.update(SETTINGS_NS, { batchDelayMs: 99 }),
    /is not volatile/,
    'update 携非 volatile 键 → 拒绝',
  );
  await assert.rejects(
    () => harness.forms.mutate(SETTINGS_NS, [{ op: 'set', path: ['batchDelayMs'], value: 1 }]),
    /is not volatile/,
    'mutate 路径寻址非 volatile 字段 → 拒绝',
  );
  assert.deepEqual(harness.patch(), { batchDelayMs: 16 }, '拒绝后 patch 原样');
});

test('schema-invalid values are refused by the host-wide config re-resolution', async () => {
  const harness = makeHarness();
  await assert.rejects(
    () => harness.forms.update(SETTINGS_NS, { language: 'klingon' }),
    (error: unknown) => error instanceof Error && error.name === 'ValidationError',
    '全 schema 重解析拒非法值（写前校验的宿主半边）',
  );
  assert.deepEqual(harness.patch(), {}, '拒写零落盘');
});

test('writes to an entry the composition does not have are refused', async () => {
  const harness = makeHarness();
  await assert.rejects(
    () => harness.forms.update('not-dsh-build', { language: 'zh' }),
    /No configurable plugin entry/,
    '条目寻址 = profile row id；没有该条目就没有该设置面',
  );
});
