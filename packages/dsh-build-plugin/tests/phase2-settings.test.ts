/**
 * Phase 2 测试（执行合同: `[test: tests/phase2-settings.test.ts]`）。
 *
 * 覆盖：Display/Status catalog、Default/Verbose/Debug/Custom 预设矩阵、完整
 * Custom 快照、session/project/user 三层显式保存、precedence 与 effective
 * 解析（defaults < base < user < project < session，后层只覆盖声明字段）、
 * project `.dsh-build/settings.yaml` 读写保形（临时目录）、legacy flat 兼容、
 * Rust 控制事件载荷（display_config/status_config/display_picker/status_picker）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, mkdirSync, writeFileSync, rmSync, readFileSync } from 'node:fs';
// 本套件断言 zh 基线文案 —— 显式钉住 locale，不受宿主 LANG/LC_ALL 漂移影响。
import { setUiLocale } from '../src/i18n.js';
setUiLocale('zh');

import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { parse } from 'yaml';

import {
  ALL_DISPLAY_ITEM_IDS,
  DISPLAY_CATALOG_GROUPS,
  DISPLAY_PRESETS,
  LOCKED_DISPLAY_ITEM_IDS,
  displayPresetItems,
  displayToMinimalMapping,
  resolveDisplayEffective,
} from '../src/config/display-catalog.js';
import {
  ALL_STATUS_ITEM_IDS,
  STATUS_CATALOG_GROUPS,
  STATUS_DEFAULTS,
  resolveStatusEffective,
} from '../src/config/status-catalog.js';
import {
  SettingsNamespaceSchema,
  buildDisplayConfigPayload,
  buildStatusConfigPayload,
  normalizeSettingsScope,
  resolveVisibilitySettings,
} from '../src/config/schema.js';
import {
  ConfigStore,
  SCOPE_IDS,
  SCOPE_LABELS,
  buildDisplayPickerPayload,
  buildStatusPickerPayload,
} from '../src/config/scopes.js';
import type { DisplayLayer, ScopeId, StatusLayer, UserSettingsScopeLike } from '../src/config/scopes.js';
import { loadWorkspaceOverlay, loadWorkspaceSettings, updateWorkspaceSection, workspaceSettingsPath } from '../src/config/workspace.js';

/** 简易 deep-merge（模拟 ctx.settings.update 的深合并语义，足够测试用）。 */
function deepMerge(base: Record<string, unknown>, patch: Record<string, unknown>): Record<string, unknown> {
  const out: Record<string, unknown> = { ...base };
  for (const [key, value] of Object.entries(patch)) {
    const prev = out[key];
    if (
      value !== null && typeof value === 'object' && !Array.isArray(value) &&
      prev !== null && typeof prev === 'object' && !Array.isArray(prev)
    ) {
      out[key] = deepMerge(prev as Record<string, unknown>, value as Record<string, unknown>);
    } else {
      out[key] = value;
    }
  }
  return out;
}

/** 模拟 ctx.settings scope：get 返回解析值，update 深合并进 user section。 */
function makeUserScope(initial: Record<string, unknown> = {}): {
  scope: UserSettingsScopeLike;
  get value(): Record<string, unknown>;
} {
  let value = structuredClone(initial);
  return {
    scope: {
      get: () => value,
      update: async (patch: object) => {
        value = deepMerge(value, patch as Record<string, unknown>);
      },
    },
    get value() {
      return value;
    },
  };
}

function tempDir(prefix: string): string {
  const dir = mkdtempSync(join(tmpdir(), prefix));
  mkdirSync(join(dir, '.dsh-build'), { recursive: true });
  return dir;
}

test('预设矩阵：default/verbose/debug 与 S1 契约逐项一致（含锁定条目恒开）', () => {
  const expected: Record<string, Partial<Record<string, boolean>>> = {
    default: {
      thinking: true, tools: true, mergeTools: true,
      // 回合导航：回合组头「回合 N」默认可见。
      turnBoundary: true, stepBoundary: false,
      // 每轮可靠耗时跟随 Worked，两模式默认一致显示。
      turnTiming: true, toolTiming: false, turnUsage: false, messageClock: false,
      contextInjection: false,
      requestRoute: false, sessionLifecycle: false, unknownFallback: false,
      // 失焦通知默认开（Grok [ui.notifications] 对齐）。
      notifications: true, copyOnSelect: true,
    },
    verbose: {
      thinking: true, tools: true, mergeTools: false,
      turnBoundary: true, stepBoundary: true,
      turnTiming: true, toolTiming: true, turnUsage: true, messageClock: false,
      contextInjection: true,
      requestRoute: true, sessionLifecycle: false, unknownFallback: false,
      notifications: true, copyOnSelect: true,
    },
    debug: {
      thinking: true, tools: true, mergeTools: false,
      turnBoundary: true, stepBoundary: true,
      turnTiming: true, toolTiming: true, turnUsage: true, messageClock: true,
      contextInjection: true,
      requestRoute: true, sessionLifecycle: true, unknownFallback: true,
      notifications: true, copyOnSelect: true,
    },
  };
  for (const preset of ['default', 'verbose', 'debug'] as const) {
    const items = displayPresetItems(preset);
    // 非锁定条目与预设表一致。
    for (const id of ALL_DISPLAY_ITEM_IDS) {
      if (LOCKED_DISPLAY_ITEM_IDS.includes(id)) continue;
      assert.equal(
        items[id],
        expected[preset]![id],
        `${preset} ${id} 与 S1 契约不一致`,
      );
    }
    // 锁定条目恒开。
    for (const id of LOCKED_DISPLAY_ITEM_IDS) {
      assert.equal(items[id], true, `${preset} 锁定条目 ${id} 恒开`);
    }
    assert.equal(Object.keys(items).length, ALL_DISPLAY_ITEM_IDS.length, '完整映射');
  }
  // 内部表只声明非锁定条目。
  assert.deepEqual(Object.keys(DISPLAY_PRESETS.default).sort(), [
    'contextInjection', 'copyOnSelect', 'mergeTools', 'messageClock', 'notifications', 'requestRoute',
    'sessionLifecycle', 'stepBoundary', 'thinking', 'toolTiming',
    'tools', 'turnBoundary', 'turnTiming', 'turnUsage', 'unknownFallback',
  ]);
});

test('effective 解析：defaults < base < user < project < session，后层只覆盖声明字段', () => {
  const effective = resolveDisplayEffective([]);
  assert.equal(effective.preset, 'default');
  assert.deepEqual(effective.items, displayPresetItems('default'));

  // base 层声明 turnBoundary:true —— 其余保持 default 组合。
  const base: DisplayLayer = { items: { turnBoundary: true } };
  const withBase = resolveDisplayEffective([base]);
  assert.equal(withBase.preset, 'default');
  assert.equal(withBase.items.turnBoundary, true);
  assert.equal(withBase.items.tools, true, 'default 值保留');

  // user 层声明 tools:false —— base 的 turnBoundary 不受影响。
  const user: DisplayLayer = { items: { tools: false } };
  const two = resolveDisplayEffective([base, user]);
  assert.equal(two.items.tools, false);
  assert.equal(two.items.turnBoundary, true, 'base 未被 user 触碰');

  // project 层声明 preset:verbose —— 组合整体替换。
  const project: DisplayLayer = { preset: 'verbose' };
  const three = resolveDisplayEffective([base, user, project]);
  assert.equal(three.preset, 'verbose');
  assert.equal(three.items.turnBoundary, true, 'verbose 组合');
  assert.equal(three.items.tools, true, 'verbose 组合覆盖 user 的 tools:false');

  // session 层只覆盖声明字段 —— project 的 verbose 组合保留其余。
  const session: DisplayLayer = { items: { messageClock: true } };
  const four = resolveDisplayEffective([base, user, project, session]);
  assert.equal(four.preset, 'verbose');
  assert.equal(four.items.messageClock, true, 'session 声明字段生效');
  assert.equal(four.items.mergeTools, false, 'verbose 组合未被动');
});

test('层内声明非 custom preset 时忽略同层 items（ctx.settings.update 陈旧快照兼容）', () => {
  // 用户先存 custom 快照，再选 preset —— update 深合并会留下旧 items。
  const stale: DisplayLayer = {
    preset: 'verbose',
    items: { mergeTools: false, messageClock: true, thinking: false },
  };
  const effective = resolveDisplayEffective([stale]);
  assert.equal(effective.preset, 'verbose');
  assert.deepEqual(effective.items, displayPresetItems('verbose'), '陈旧 items 被忽略');
});

test('custom 保存完整 items 快照并原样生效（锁定条目仍恒开）', () => {
  const snapshot = { ...displayPresetItems('verbose'), tools: false, turnTiming: false };
  const layer: DisplayLayer = { preset: 'custom', items: snapshot };
  const effective = resolveDisplayEffective([layer]);
  assert.equal(effective.preset, 'custom');
  for (const id of ALL_DISPLAY_ITEM_IDS) {
    assert.equal(effective.items[id], snapshot[id], `${id} 快照值`);
  }
  for (const id of LOCKED_DISPLAY_ITEM_IDS) {
    assert.equal(effective.items[id], true, `${id} 锁定恒开`);
  }
});

test('锁定条目恒 true：层显式关闭也无效', () => {
  const layer: DisplayLayer = {
    items: { user: false, assistant: false, compaction: false, unknownFallback: false, thinking: false },
  };
  const effective = resolveDisplayEffective([layer]);
  assert.equal(effective.items.thinking, false, '非锁定条目可关');
  for (const id of LOCKED_DISPLAY_ITEM_IDS) {
    assert.equal(effective.items[id], true, `${id} 无法关闭`);
  }
});

test('displayToMinimalMapping：showTool=tools、showThinking=thinking、showTurn=turnBoundary、showStep=stepBoundary', () => {
  const items = resolveDisplayEffective([]).items;
  assert.deepEqual(displayToMinimalMapping(items), {
    showTool: items.tools,
    showThinking: items.thinking,
    showTurn: items.turnBoundary,
    showStep: items.stepBoundary,
  });
  assert.deepEqual(
    displayToMinimalMapping({ ...items, tools: false, turnBoundary: true }),
    { showTool: false, showThinking: items.thinking, showTurn: true, showStep: items.stepBoundary },
  );
});

test('status：额外 statusline 默认关闭；三个边框信息项也可按需额外展示', () => {
  // 额外 statusline 数据行默认关闭，不留空行。
  // model/reasoningEffort/permissionSandbox 的基础信息常驻 composer 底边框，
  // 但同名的 /statusline 条目默认关，显式开启后才额外生成数据行。
  // （追补）：运行状态与计时与 held>0 的队列徽标
  // 默认开，排队消息预览按 Grok 形态默认关（队列反馈仍由 dock/chip/摘要保留）。
  assert.deepEqual(
    Object.entries(STATUS_DEFAULTS)
      .filter(([, v]) => v)
      .map(([k]) => k)
      .sort(),
    ['activity', 'queueBadge'],
  );
  const effective = resolveStatusEffective([]);
  assert.equal(effective.model, false, '模型数据行默认关；基础信息在 composer 边框');
  assert.equal(effective.reasoningEffort, false, '推理强度数据行默认关');
  assert.equal(effective.permissionSandbox, false, '权限数据行默认关；边框常驻');
  assert.equal(effective.provider, false, 'provider 不在 Grok 信息行形态内，维持默认关');
  assert.equal(effective.activity, true, '运行状态与计时默认开');
  assert.equal(effective.queueBadge, true, '排队条数默认开（仅 held>0 出现）');
  const quiet = resolveStatusEffective([{ items: { activity: false, queueBadge: false } }]);
  assert.equal(quiet.activity, false, '运行状态与计时可关');
  assert.equal(quiet.queueBadge, false, '排队条数可关');
  const user: StatusLayer = { items: { model: true, context: true } };
  const layered = resolveStatusEffective([user, { items: { turnElapsed: true } }]);
  assert.equal(layered.model, true, '显式开启 model 后额外数据行生效');
  assert.equal(layered.context, true, '额外 statusline 条目仍可按需打开');
  assert.equal(layered.turnElapsed, true, '后层覆盖');
  assert.equal(layered.cacheHit, false, '未声明字段保留默认');
  const off = resolveStatusEffective([{ items: { model: false, permissionSandbox: false } }]);
  assert.equal(off.model, false, '显式关闭只隐藏额外数据行，不影响边框基础信息');
  assert.equal(off.permissionSandbox, false);
  // 旧快照缺 activity/queueBadge 键：按默认补齐，不要求迁移。
  const legacySnapshot = resolveStatusEffective([{ items: { turnElapsed: true } }]);
  assert.equal(legacySnapshot.activity, true, '旧快照缺 activity → 默认开');
  assert.equal(legacySnapshot.queueBadge, true, '旧快照缺 queueBadge → 默认开');
});

test('normalizeSettingsScope：legacy flat 键按契约映射为 display items', () => {
  const scope = normalizeSettingsScope({
    showTool: false,
    showThinking: true,
    thinkingCollapsed: false,
    showTurn: true,
    showStep: false,
  });
  assert.deepEqual(scope.displayPatch, {
    items: { tools: false, thinking: true, turnBoundary: true, stepBoundary: false },
  });
  assert.deepEqual(scope.legacyVisibilityPatch, {
    showTool: false,
    showThinking: true,
    thinkingCollapsed: false,
    showTurn: true,
    showStep: false,
  });
  assert.deepEqual(scope.statusPatch, {});
});

test('normalizeSettingsScope：display/status 段 + display.items 优先于 legacy flat + 噪声忽略', () => {
  const scope = normalizeSettingsScope({
    showTool: false,
    display: { preset: 'custom', items: { tools: true, thinking: false, bogus: 1 } },
    status: { items: { model: true, nope: 'x' } },
    other: 42,
  });
  assert.deepEqual(scope.displayPatch, { preset: 'custom', items: { tools: true, thinking: false } });
  assert.deepEqual(scope.statusPatch, { items: { model: true } });
  // 非法 preset / 非对象输入全部收敛为空层。
  assert.deepEqual(normalizeSettingsScope({ display: { preset: 'bogus' } }).displayPatch, {});
  assert.deepEqual(normalizeSettingsScope(null), { displayPatch: {}, statusPatch: {}, languagePatch: {}, startupModePatch: {}, sessionStartupPatch: {}, jobOutputThrottlePatch: {}, legacyVisibilityPatch: {} });
  assert.deepEqual(normalizeSettingsScope(42), { displayPatch: {}, statusPatch: {}, languagePatch: {}, startupModePatch: {}, sessionStartupPatch: {}, jobOutputThrottlePatch: {}, legacyVisibilityPatch: {} });
});

test('SettingsNamespaceSchema：接受 Phase 1 legacy flat 文档，拒绝非法 preset', () => {
  // legacy flat（Phase 1 文档）与空 section 均可通过。
  const legacy = SettingsNamespaceSchema({ showThinking: false, showTurn: true });
  assert.equal(legacy.showThinking, false);
  assert.equal(legacy.showTurn, true);
  const withSections = SettingsNamespaceSchema({
    display: { preset: 'verbose', items: { tools: true } },
    status: { items: { model: true } },
  });
  assert.equal(withSections.display.preset, 'verbose');
  assert.equal(withSections.display.items.tools, true);
  assert.equal(withSections.status.items.model, true);
  assert.throws(() => SettingsNamespaceSchema({ display: { preset: 'bogus' } } as never), /expected/);
});

test('ConfigStore：session 内存层 + user scope 层 + project yaml 层，三层互不污染', async () => {
  const dir = tempDir('dsh-build-phase2-store-');
  try {
    const user = makeUserScope();
    const store = new ConfigStore(user.scope, () => dir);

    // session 层：仅内存。
    store.applyDisplaySettings({ preset: 'verbose' }, 'session', () => false);
    assert.deepEqual(store.displaySession(), { preset: 'verbose', overrides: {} });
    assert.deepEqual(store.displayUser(), {}, 'user 层未污染');
    assert.equal(store.displayProject(), null, 'project 层未写文件');

    // user 层：display + status 经 update 落 scope。
    await user.scope.update({ display: { preset: 'custom', items: { tools: false } } });
    await user.scope.update({ status: { items: { model: true } } });
    assert.deepEqual(store.displayUser(), { preset: 'custom', items: { tools: false } });
    assert.deepEqual(store.statusUser(), { items: { model: true } });
    assert.deepEqual(store.displaySession(), { preset: 'verbose', overrides: {} }, 'session 层未污染');

    // project 层：写 .dsh-build/settings.yaml 并可读回。
    await updateWorkspaceSection(workspaceSettingsPath(dir), () => ({
      display: { preset: 'debug' }, status: { items: { llmTime: true, tokPerSec: true } },
    }));
    assert.deepEqual(store.displayProject(), { preset: 'debug' });
    assert.deepEqual(store.statusProject(), { items: { llmTime: true, tokPerSec: true } });
    assert.deepEqual(store.displayUser(), { preset: 'custom', items: { tools: false } }, 'user 层未污染');

    // 完整 effective：session < project < user 的 precedence。
    const effective = resolveDisplayEffective([
      store.displayUser(),
      store.displayProject() ?? {},
      store.displaySession(),
    ]);
    assert.equal(effective.preset, 'verbose', 'session 层最高');
    assert.deepEqual(effective.items, displayPresetItems('verbose'));
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('project yaml：read-modify-write 保留其他 section 与 legacy flat 键', async () => {
  const dir = tempDir('dsh-build-phase2-rw-');
  try {
    writeFileSync(
      join(dir, '.dsh-build', 'settings.yaml'),
      [
        'dsh-build-workspace:',
        '  showTurn: true',
        '  display:',
        '    preset: default',
        'other-section:',
        '  anything: 1',
        '',
      ].join('\n'),
      'utf8',
    );
    await updateWorkspaceSection(workspaceSettingsPath(dir), () => ({ display: { preset: 'verbose' } }));
    const text = readFileSync(join(dir, '.dsh-build', 'settings.yaml'), 'utf8');
    const doc = parse(text) as Record<string, unknown>;
    // 其他 section 保留。
    assert.deepEqual((doc['other-section'] as Record<string, unknown>).anything, 1);
    // display 段被替换为 verbose（旧 preset:default 被覆盖）。
    const ws = doc['dsh-build-workspace'] as Record<string, unknown>;
    assert.deepEqual(ws.display, { preset: 'verbose' });
    assert.equal(ws.showTurn, true, 'legacy flat 键保留');
    // 读回一致。
    assert.deepEqual(loadWorkspaceSettings(dir)?.display, { preset: 'verbose' });

    // status 写与 display 共存。
    await updateWorkspaceSection(workspaceSettingsPath(dir), () => ({ status: { items: { context: false } } }));
    const doc2 = parse(readFileSync(join(dir, '.dsh-build', 'settings.yaml'), 'utf8')) as Record<string, unknown>;
    const ws2 = doc2['dsh-build-workspace'] as Record<string, unknown>;
    assert.deepEqual(ws2.display, { preset: 'verbose' }, 'display 不被 status 写破坏');
    assert.deepEqual(ws2.status, { items: { context: false } });
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('workspace 读：namespaced display/status 段 + flat-only 文件兼容；坏文件返回 null', () => {
  const dir = tempDir('dsh-build-phase2-ws-');
  try {
    // flat-only（Phase 1 手写形状）：legacy 读出，display/status 无。
    writeFileSync(join(dir, '.dsh-build', 'settings.yaml'), 'showStep: true\nshowTool: false\n', 'utf8');
    const flat = loadWorkspaceSettings(dir);
    assert.deepEqual(flat?.legacy, { showStep: true, showTool: false });
    assert.equal(flat?.display, undefined);
    // 缺失/坏文件。
    assert.equal(loadWorkspaceSettings(undefined), null);
    assert.equal(loadWorkspaceSettings(join(dir, 'no-such')), null);
    writeFileSync(join(dir, '.dsh-build', 'settings.yaml'), ':: nope [\n', 'utf8');
    const bad = loadWorkspaceSettings(dir);
    assert.ok(
      bad === null || (bad.display === undefined && bad.status === undefined && bad.legacy === undefined),
      'malformed YAML contained（null 或空层，绝不抛错/带垃圾键）',
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('display_config / status_config 载荷（version 2 + minimal 映射）', () => {
  const effective = resolveDisplayEffective([
    { preset: 'verbose' },
    { items: { tools: false } },
  ]);
  const display = buildDisplayConfigPayload(effective, 'auto');
  assert.equal(display.version, 2);
  assert.equal(display.preset, 'verbose');
  assert.equal(display.items.tools, false);
  assert.deepEqual(display.minimal, {
    showTool: false,
    showThinking: true,
    showTurn: true,
    showStep: true,
  });
  assert.deepEqual(display.thinking, { default: 'auto', revision: 0 });
  const status = buildStatusConfigPayload(resolveStatusEffective([{ items: { model: true } }]));
  assert.equal(status.version, 2);
  assert.equal(status.items.model, true);
  assert.equal(status.items.turnElapsed, false, '额外 statusline 默认关闭（DF02）');
});

test('display_picker / status_picker 载荷：catalog + current + scopes', () => {
  const effective = resolveDisplayEffective([{ preset: 'custom', items: { tools: false } }]);
  const display = buildDisplayPickerPayload(effective, SCOPE_IDS);
  const flat = display.catalog.groups.flatMap((g) => g.items);
  assert.deepEqual(flat.map((i) => i.id), ALL_DISPLAY_ITEM_IDS.filter(id => !LOCKED_DISPLAY_ITEM_IDS.some(locked => locked === id)));
  for (const id of LOCKED_DISPLAY_ITEM_IDS) {
    assert.equal(display.current.items[id], true);
  }
  assert.equal(flat.find((i) => i.id === 'tools')!.locked, false);
  assert.equal(flat.find((i) => i.id === 'tools')!.label.length > 0, true, '中文 label');
  assert.deepEqual(display.current, { preset: 'custom', items: effective.items });
  assert.deepEqual(display.scopes, ['session', 'project', 'user']);
  assert.ok(display.catalog.groups.length > 1, '多分组');
  // presets 扩展：预设 → 完整 items 快照，Rust 导航即预览数据源。
  assert.deepEqual(
    display.presets.map((p) => p.id),
    ['default', 'verbose', 'debug', 'custom'],
  );
  for (const preset of display.presets) {
    assert.deepEqual(preset.items, displayPresetItems(preset.id), `${preset.id} 快照与 catalog 一致`);
  }
  // custom 无固定组合：快照为空表，预览由 Rust 勾选工作副本承担。
  assert.deepEqual(display.presets.find((p) => p.id === 'custom')!.items, {});

  const status = buildStatusPickerPayload(resolveStatusEffective([]), SCOPE_IDS);
  assert.deepEqual(status.catalog.groups.map((g) => g.id), ['session', 'progress', 'usage']);
  assert.deepEqual(
    status.catalog.groups.flatMap((g) => g.items.map((i) => i.id)),
    ALL_STATUS_ITEM_IDS,
  );
  // 常驻反馈开关进进度组，label 可发现。
  assert.deepEqual(
    status.catalog.groups.find((g) => g.id === 'progress')!.items.slice(-2),
    [
      { id: 'activity', label: '运行状态与计时' },
      { id: 'queueBadge', label: '排队条数' },
    ],
  );
  assert.deepEqual(status.current.items, STATUS_DEFAULTS);
  assert.deepEqual(status.scopes, ['session', 'project', 'user']);
});

test('scope 标签（command_result 反馈文案用）', () => {
  assert.equal(SCOPE_LABELS.session, '当前会话');
  assert.equal(SCOPE_LABELS.project, '当前项目');
  assert.equal(SCOPE_LABELS.user, '用户默认');
  assert.deepEqual(SCOPE_IDS, ['session', 'project', 'user']);
});

test('S4 showTimeline：flat 层解析 + ConfigStore 三层保存 + display_config 快照', async () => {
  const defaults = resolveVisibilitySettings({}, {}, {}, {});
  assert.equal(defaults.showTimeline, false, 'opt-in default');
  assert.equal(
    resolveVisibilitySettings({}, { showTimeline: true }, {}, {}).showTimeline,
    true,
    'user layer enables',
  );
  assert.equal(
    resolveVisibilitySettings({}, { showTimeline: true }, { showTimeline: false }, {}).showTimeline,
    false,
    'project overrides user',
  );
  assert.equal(
    resolveVisibilitySettings({}, {}, {}, { showTimeline: true }).showTimeline,
    true,
    'session overrides project',
  );
  const dir = tempDir('dsh-build-s4-showtimeline-');
  try {
    const user = makeUserScope();
    const store = new ConfigStore(user.scope, () => dir);
    store.applyScalarSettings({ showTimeline: true }, 'session');
    assert.equal(store.visibilitySession().showTimeline, true);
    await updateWorkspaceSection(workspaceSettingsPath(dir), () => ({ showTimeline: true }));
    assert.deepEqual(loadWorkspaceOverlay(dir), { showTimeline: true });
    await user.scope.update({ showTimeline: true });
    assert.equal(normalizeSettingsScope(user.scope.get()).legacyVisibilityPatch.showTimeline, true);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
  const payload = buildDisplayConfigPayload(
    resolveDisplayEffective([{ preset: 'default' }]),
    'auto',
    true,
  );
  assert.deepEqual(payload.timeline, { enabled: true });
});

test('a missing working directory leaves the project scope unavailable', () => {
  const store = new ConfigStore(null, () => undefined);
  assert.throws(() => store.projectSettingsPath(), /working directory/);
  store.applyDisplaySettings({ preset: 'debug' }, 'session', () => false);
  assert.equal(store.displaySession().preset, 'debug');
});
