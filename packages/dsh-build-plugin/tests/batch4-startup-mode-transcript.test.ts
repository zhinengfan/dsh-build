/**
 * acceptance tests（TS 侧）：
 *
 * - 启动模式配置：normalize / 三层 scope 解析 precedence / ConfigStore 保存
 *   （session 内存、project yaml、user ctx.settings）/ display_picker 载荷
 *   携带启动模式行；
 * `/transcript` 逃逸面： 注册（options.transcriptEvent），handler 推
 *   `transcript_request` 控制事件，不进模型；
 * - `chatStartEvent` 携带 `startupScreenMode`（remember → lastScreenMode 折算
 *   由 index.ts 内部闭包承担，此处钉住载荷面）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { setUiLocale } from '../src/i18n.js';
setUiLocale('zh');

import {
  STARTUP_MODE_OPTIONS,
  normalizeSettingsScope,
  normalizeStartupModeSection,
} from '../src/config/schema.js';
import type { StartupModeSetting } from '../src/config/schema.js';
import {
  ConfigStore,
  SCOPE_IDS,
  buildDisplayPickerPayload,
  buildSettingsPickerPayload,
  resolveStartupModeEffective,
} from '../src/config/scopes.js';
import { displayPresetItems, resolveDisplayEffective } from '../src/config/display-catalog.js';
import { loadWorkspaceSettings, updateWorkspaceSection, workspaceSettingsPath } from '../src/config/workspace.js';
import { chatStartEvent } from '../src/index.js';
import { CommandBridge } from '../src/commands.js';
import type { CommandRuntimeLike } from '../src/commands.js';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { PresentationEvent } from '../src/types.js';

const agent = { id: 'agent-1' } as unknown as Agent;


test('startupMode：词表与 normalize（非法值安全忽略）', () => {
  assert.deepEqual([...STARTUP_MODE_OPTIONS], ['fullscreen', 'minimal', 'remember']);
  assert.deepEqual(normalizeStartupModeSection('minimal'), { startupMode: 'minimal' });
  assert.deepEqual(normalizeStartupModeSection('bogus'), {});
  assert.deepEqual(normalizeStartupModeSection(null), {});
  assert.deepEqual(normalizeStartupModeSection(undefined), {});
  // normalizeSettingsScope 收敛。
  assert.deepEqual(normalizeSettingsScope({ startupMode: 'remember' }).startupModePatch, {
    startupMode: 'remember',
  });
  assert.deepEqual(normalizeSettingsScope({ startupMode: 'nope' }).startupModePatch, {});
});

test('startupMode：解析 precedence default(fullscreen) < user < project < session', () => {
  assert.equal(resolveStartupModeEffective([]), 'fullscreen', 'schema default');
  assert.equal(
    resolveStartupModeEffective([{ startupMode: 'minimal' }]),
    'minimal',
    '单层覆盖',
  );
  assert.equal(
    resolveStartupModeEffective([
      { startupMode: 'minimal' },
      { startupMode: 'remember' },
      {},
      { startupMode: 'fullscreen' },
    ]),
    'fullscreen',
    'session 层最高',
  );
  // 空层不覆盖。
  assert.equal(resolveStartupModeEffective([{}, { startupMode: 'minimal' }, {}]), 'minimal');
});


test('startupMode：读取项目文件中的启动模式', async () => {
  const dir = mkdtempSync(join(tmpdir(), 'dsh-b4-startup-'));
  try {
    const store = new ConfigStore(null, () => dir);
    assert.deepEqual(store.startupModeUser(), {}, 'user scope 未注册 → 空层');

    // project 层（workspace yaml，read-modify-write）。
    await updateWorkspaceSection(workspaceSettingsPath(dir), () => ({ startupMode: 'remember' }));
    assert.deepEqual(store.startupModeProject(), { startupMode: 'remember' });
    const settings = loadWorkspaceSettings(dir);
    assert.equal(settings?.startupMode, 'remember');
    const raw = readFileSync(join(dir, '.dsh-build', 'settings.yaml'), 'utf8');
    assert.ok(raw.includes('dsh-build-workspace'), 'namespace 段写入');
    assert.ok(raw.includes('startupMode'), 'startupMode 键写入');

    // 直接写文件层（模拟另一进程写入）→ 读取归一化。
    await updateWorkspaceSection(workspaceSettingsPath(dir), () => ({ startupMode: 'fullscreen' }));
    assert.deepEqual(store.startupModeProject(), { startupMode: 'fullscreen' });

  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test('startupMode：已从 display_picker 迁入 settings_picker（S2 负向契约）', () => {
  const effective = resolveDisplayEffective([{ preset: 'default' }]);
  const display = buildDisplayPickerPayload(effective, SCOPE_IDS);
  // 负向契约：/display 载荷不再有启动模式行，显示项照旧。
  assert.equal('startupMode' in display.current, false);
  assert.equal('startupModes' in display, false);
  assert.deepEqual(display.current.items, displayPresetItems('default'));
  // /settings 的字段表承载它（词表与显示名由 TS 侧给出）。
  const settings = buildSettingsPickerPayload({
    values: { language: 'zh', startupMode: 'remember', sessionStartup: 'claim', jobOutputThrottle: '1s' },
    scope: 'user',
    revision: 2,
  });
  const startupMode = settings.fields.find((field) => field.id === 'startupMode');
  assert.equal(startupMode?.kind, 'enum');
  assert.equal(startupMode?.value, 'remember');
  assert.deepEqual(startupMode?.options?.map((option) => option.id), [
    'fullscreen',
    'minimal',
    'remember',
  ]);
});


function fakeRuntime() {
  const registry = new Map<string, { name: string; handler: () => { kind: 'success' | 'error'; text?: string } }>();
  return {
    runtime: {
      list() {
        return [...registry.values()];
      },
      register(def: { name: string; handler: () => { kind: 'success' | 'error'; text?: string } }) {
        registry.set(def.name, def);
        return () => registry.delete(def.name);
      },
      async execute(_a: Agent, line: string, _images: readonly string[], _s: AbortSignal) {
        const name = line.trim().split(' ')[0]!.slice(1);
        const def = registry.get(name);
        if (def === undefined) return undefined;
        return { commandId: `cmd-${name}`, result: def.handler() };
      },
    } as unknown as CommandRuntimeLike,
    has(name: string) {
      return registry.has(name);
    },
  };
}

/** 最小 options 面（必填成员给 no-op 存根；本套件只驱动 screenMode/transcript）。 */
function bridgeOptions(extra: {
  screenModeEvent: (mode: 'fullscreen' | 'minimal') => PresentationEvent;
  transcriptEvent?: () => PresentationEvent;
}): never {
  return {
    displayPickerEvent: () => ({
      seq: 0xffffffff,
      kind: 'display_picker',
      payload: {},
      control: true,
    }),
    statusPickerEvent: () => ({
      seq: 0xffffffff,
      kind: 'status_picker',
      payload: {},
      control: true,
    }),
    expandEvent: () => ({ seq: 0xffffffff, kind: 'expand', payload: {}, control: true }),
    rewindPickerEvent: () => ({
      seq: 0xffffffff,
      kind: 'rewind_picker',
      payload: {},
      control: true,
    }),
    modelPickerEvent: () => ({
      seq: 0xffffffff,
      kind: 'model_picker',
      payload: {},
      control: true,
    }),
    permissionPickerEvent: () => ({
      seq: 0xffffffff,
      kind: 'permission_picker',
      payload: {},
      control: true,
    }),
    ...extra,
  } as never;
}

test('/transcript：DEC-10 注册 + handler 推 transcript_request 控制事件', async () => {
  const pushed: PresentationEvent[] = [];
  const { runtime, has } = fakeRuntime();
  const bridge = new CommandBridge(
    (e) => pushed.push(e),
    () => {},
    bridgeOptions({
      screenModeEvent: (mode) => ({
        seq: 0xffffffff,
        kind: 'screen_mode',
        payload: { mode },
        control: true,
      }),
      transcriptEvent: () => ({
        seq: 0xffffffff,
        kind: 'transcript_request',
        payload: {},
        control: true,
      }),
    }),
  );
  bridge.install({ commands: runtime, on: () => () => false }, agent);
  assert.ok(has('transcript'), '/transcript registered into the shared registry');

  const result = await bridge.execute({ commands: runtime } as never, agent, '/transcript');
  // executed 不带 outcome —— 结算臂不再派生
  // 「已请求全量转写」command_result，避免覆盖 Rust 的落地反馈
  // （Fullscreen「时间线即全量历史」/ Minimal 打印态提示）。
  assert.deepEqual(result, { kind: 'executed' });
  const event = pushed.find((e) => e.kind === 'transcript_request');
  assert.ok(event, 'transcript_request control pushed');
  assert.equal(event!.control, true, 'control tier — never durable');
});

test('/transcript：未提供 transcriptEvent 时不注册（降级面）', async () => {
  const { runtime, has } = fakeRuntime();
  const bridge = new CommandBridge(() => {}, () => {}, bridgeOptions({
    screenModeEvent: (mode) => ({
      seq: 0xffffffff,
      kind: 'screen_mode',
      payload: { mode },
      control: true,
    }),
  }));
  bridge.install({ commands: runtime, on: () => () => false }, agent);
  assert.ok(!has('transcript'), 'no /transcript on degraded surfaces');
});


test('chatStartEvent：startupScreenMode 载荷（缺省省略）', () => {
  const minimal = chatStartEvent('a1', '/tmp', undefined, undefined, 'minimal');
  assert.equal(minimal.kind, 'chat_start');
  assert.equal((minimal.payload as Record<string, unknown>).startupScreenMode, 'minimal');
  const absent = chatStartEvent('a1', '/tmp');
  assert.equal(
    (absent.payload as Record<string, unknown>).startupScreenMode,
    undefined,
    'no key when unset (fullscreen default stays Rust-side)',
  );
});

// 类型面哨兵：StartupModeSetting 词表编译期对齐（运行时只钉 key 集合）。
test('startupMode：类型词表哨兵', () => {
  const all: readonly StartupModeSetting[] = ['fullscreen', 'minimal', 'remember'];
  assert.deepEqual([...all], [...STARTUP_MODE_OPTIONS]);
});
