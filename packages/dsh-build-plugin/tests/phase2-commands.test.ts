import { CommandDefinitionId } from '@deepseek-ai/dsh-commands';
/**
 * Phase 2 命令桥测试（`/display` `/statusline` + `/fullscreen` / `/full`
 * `/minimal` `/expand`；执行合同 `[test: packages/dsh-build-plugin/tests/phase2-commands.test.ts]`）。
 *
 * 覆盖：纯 TUI 命令通过 `ctx.commands` 动态发现与执行（不经模型、无 Rust
 * raw-slash 旁路）；handler 推送对应控制事件并返回 success，且 success text
 * 经 `execute` 的 `result.text` 回传（不再丢弃）；带多余参数同样打开 picker
 * （不实现参数形态）；`/exit` 与 `/quit` 双注册不回归；install 未提供
 * picker options 时只注册 `/exit` `/quit`（保持旧测试兼容）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

// 本套件断言 zh 基线文案 —— 显式钉住 locale，不受宿主 LANG/LC_ALL 漂移影响。
import { setUiLocale } from '../src/i18n.js';
setUiLocale('zh');

import { CommandBridge } from '../src/commands.js';
import type { CommandBridgeOptions, CommandRuntimeLike } from '../src/commands.js';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { PresentationEvent } from '../src/types.js';
import { displayPresetItems, resolveDisplayEffective } from '../src/config/display-catalog.js';
import { resolveStatusEffective } from '../src/config/status-catalog.js';
import {
  SCOPE_IDS,
  buildDisplayPickerPayload,
  buildStatusPickerPayload,
} from '../src/config/scopes.js';
import { ALL_DISPLAY_ITEM_IDS, LOCKED_DISPLAY_ITEM_IDS } from '../src/config/display-catalog.js';
import { ALL_STATUS_ITEM_IDS } from '../src/config/status-catalog.js';

const agent = { id: 'agent-1' } as unknown as Agent;

function fakeRuntime(overrides: Partial<CommandRuntimeLike> = {}): CommandRuntimeLike {
  const registry = new Map<string, { name: string; description: string; handler: () => { kind: 'success' | 'error'; text?: string } | Promise<{ kind: 'success' | 'error'; text?: string }> }>();
  return {
    list(a) {
      assert.equal(a, agent, 'list scoped to the exact agent');
      return [...registry.values()];
    },
    register(def) {
      registry.set(def.name, def);
      return () => registry.delete(def.name);
    },
    async execute(a, line, _signal) {
      assert.equal(a, agent, 'execute scoped to the exact agent');
      const name = line.trim().split(' ')[0]!.slice(1);
      const def = registry.get(name);
      if (def === undefined) return undefined;
      const result = await def.handler();
      return { commandId: `cmd-${name}`, result };
    },
    ...overrides,
  };
}

/** 构造与 index.ts wiring 一致的 picker 事件（真实 payload builder）。 */
function bridgeOptions(): CommandBridgeOptions {
  const displayEffective = resolveDisplayEffective([]);
  const statusEffective = resolveStatusEffective([]);
  return {
    displayPickerEvent: () => ({
      seq: 0xffffffff,
      kind: 'display_picker' as const,
      payload: buildDisplayPickerPayload(displayEffective, SCOPE_IDS),
      control: true,
    }),
    statusPickerEvent: () => ({
      seq: 0xffffffff,
      kind: 'status_picker' as const,
      payload: buildStatusPickerPayload(statusEffective, SCOPE_IDS),
      control: true,
    }),
    usageEvent: () => ({
      seq: 0xffffffff,
      kind: 'usage' as const,
      payload: {},
      control: true,
    }),
    screenModeEvent: (mode) => ({
      seq: 0xffffffff,
      kind: 'screen_mode',
      payload: { mode },
      control: true,
    }),
    expandEvent: () => ({
      seq: 0xffffffff,
      kind: 'expand',
      payload: {},
      control: true,
    }),
    rewindPickerEvent: () => ({
      seq: 0xffffffff,
      kind: 'rewind_picker' as const,
      payload: { sourceSessionId: 'session-1', turns: [] },
      control: true,
    }),
    // `/model` / `/permission` picker 事件（测试用 stub）。
    modelPickerEvent: () => ({
      seq: 0xffffffff,
      kind: 'model_picker' as const,
      payload: { stage: 'providers', revision: 1, providers: [], current: {} },
      control: true,
    }),
    permissionPickerEvent: () => ({
      seq: 0xffffffff,
      kind: 'permission_picker' as const,
      payload: { revision: 1, options: [], currentValue: 'custom' },
      control: true,
    }),
  };
}

test('/display 经 registry 执行：handler 推送 display_picker 控制事件并返回 success', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new CommandBridge((e) => pushed.push(e), () => {}, bridgeOptions());
  const runtime = fakeRuntime();
  bridge.install(
    { commands: runtime, on: () => () => false },
    agent,
  );

  const names = runtime.list(agent).map((d) => d.name).sort();
  assert.deepEqual(
    names,
    ['diff', 'display', 'effort', 'exit', 'expand', 'fork', 'full', 'fullscreen', 'minimal', 'model', 'quit', 'rename', 'rewind', 'status', 'statusline', 'timeline', 'undo', 'usage'],
    '共享 registry 包含全部已启用的 TUI 命令',
  );

  // 打开反馈静默化 —— 面板即反馈，handler 不再发 hint。
  const outcome = await bridge.execute({ commands: runtime }, agent, '/display');
  assert.deepEqual(outcome, { kind: 'executed', outcome: 'success' });
  const picker = pushed.find((e) => e.kind === 'display_picker');
  assert.ok(picker !== undefined, 'display_picker 控制事件被推送');
  assert.equal(picker!.control, true);
  assert.equal(picker!.seq, 0xffffffff);
  const payload = picker!.payload as {
    catalog: { groups: Array<{ id: string; label: string; items: Array<{ id: string; label: string; locked: boolean }> }> };
    current: { preset: string; items: Record<string, boolean> };
    scopes: string[];
  };
  const flat = payload.catalog.groups.flatMap((g) => g.items);
  assert.deepEqual(flat.map((i) => i.id), ALL_DISPLAY_ITEM_IDS.filter(id => !LOCKED_DISPLAY_ITEM_IDS.some(locked => locked === id)));
  assert.deepEqual(payload.catalog.groups.map((g) => g.label), ['核心', '内容', '时间线', '元数据', '环境', '回退']);
  assert.deepEqual(payload.current.preset, 'default');
  assert.deepEqual(payload.current.items, displayPresetItems('default'));
  assert.deepEqual(payload.scopes, ['session', 'project', 'user']);
  assert.ok(flat.every(item => !item.locked));
});

test('/fullscreen 与 /full 共享同一 handler；/minimal 经 registry 切换 current-session renderer', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new CommandBridge((e) => pushed.push(e), () => {}, bridgeOptions());
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/minimal'), {
    kind: 'executed',
    text: '已切换到 Minimal',
    outcome: 'success',
  });
  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/fullscreen'), {
    kind: 'executed',
    text: '已切换到 Fullscreen',
    outcome: 'success',
  });
  // `/full` 是第二个注册 token，执行结果与 `/fullscreen` 逐字相同
  // （同一 handler、同一 control 事件），不产生第二套模式状态。
  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/full'), {
    kind: 'executed',
    text: '已切换到 Fullscreen',
    outcome: 'success',
  });
  const entries = runtime.list(agent).filter((d) => d.name === 'fullscreen' || d.name === 'full');
  assert.deepEqual(entries.map((d) => d.name), ['fullscreen', 'full']);
  assert.equal(entries[0]!.description, entries[1]!.description, '两个名字共享同一描述（补全同源）');
  assert.equal(entries[0]!.input, undefined);
  assert.equal(entries[1]!.input, undefined);
  assert.deepEqual(
    pushed.filter((event) => event.kind === 'screen_mode').map((event) => event.payload),
    [{ mode: 'minimal' }, { mode: 'fullscreen' }, { mode: 'fullscreen' }],
  );
  assert.ok(pushed.filter((event) => event.kind === 'screen_mode').every((event) => event.control === true));
});

test('/expand 经 registry 请求 Minimal committed block 完整重印', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new CommandBridge((event) => pushed.push(event), () => {}, bridgeOptions());
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/expand'), {
    kind: 'executed',
    outcome: 'success',
  });
  assert.deepEqual(
    pushed.find((event) => event.kind === 'expand'),
    { seq: 0xffffffff, kind: 'expand', payload: {}, control: true },
  );
});

test('/statusline 经 registry 执行：handler 推送 status_picker 控制事件', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new CommandBridge((e) => pushed.push(e), () => {}, bridgeOptions());
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  // 打开反馈静默化（面板即反馈）。
  const outcome = await bridge.execute({ commands: runtime }, agent, '/statusline');
  assert.deepEqual(outcome, { kind: 'executed', outcome: 'success' });
  const picker = pushed.find((e) => e.kind === 'status_picker');
  assert.ok(picker !== undefined, 'status_picker 控制事件被推送');
  const payload = picker!.payload as {
    catalog: { groups: Array<{ id: string; label: string; items: Array<{ id: string; label: string }> }> };
    current: { items: Record<string, boolean> };
    scopes: string[];
  };
  assert.deepEqual(payload.catalog.groups.map((g) => g.id), ['session', 'progress', 'usage']);
  assert.deepEqual(
    payload.catalog.groups.flatMap((g) => g.items.map((i) => i.id)),
    ALL_STATUS_ITEM_IDS,
  );
  assert.deepEqual(payload.current.items, resolveStatusEffective([]));
  assert.deepEqual(payload.scopes, ['session', 'project', 'user']);
});

test('/usage 经 registry 执行：handler 只推送空载荷 usage 控制事件', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new CommandBridge((e) => pushed.push(e), () => {}, bridgeOptions());
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  const outcome = await bridge.execute({ commands: runtime }, agent, '/usage');
  assert.deepEqual(outcome, { kind: 'executed', outcome: 'success' });
  const events = pushed.filter((event) => event.kind === 'usage');
  assert.deepEqual(events, [
    { seq: 0xffffffff, kind: 'usage', payload: {}, control: true },
  ]);
});

test('/display 带多余参数同样打开 picker（S1 不实现参数形态）', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new CommandBridge((e) => pushed.push(e), () => {}, bridgeOptions());
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  const outcome = await bridge.execute({ commands: runtime }, agent, '/display extra args');
  assert.deepEqual(outcome, { kind: 'executed', outcome: 'success' });
  assert.equal(pushed.filter((e) => e.kind === 'display_picker').length, 1);
});

test('/exit 与 /quit 同 handler：都注册进同一 registry、执行触发退出回调，且不推送 picker 事件', async () => {
  let quitCalled = 0;
  const pushed: PresentationEvent[] = [];
  const bridge = new CommandBridge((e) => pushed.push(e), () => { quitCalled += 1; }, bridgeOptions());
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);
  const entries = runtime
    .list(agent)
    .filter((d) => d.name === 'exit' || d.name === 'quit') as unknown as Array<{
    name: string;
    description: string;
    handler: () => unknown;
  }>;
  assert.deepEqual(entries.map((d) => d.name), ['exit', 'quit'], '两个 token 都进入 registry');
  assert.equal(entries[0]!.description, entries[1]!.description, '共享同一描述（补全同源）');
  assert.equal(entries[0]!.handler, entries[1]!.handler, '共享同一 handler 实例');
  await bridge.execute({ commands: runtime }, agent, '/exit');
  await bridge.execute({ commands: runtime }, agent, '/quit');
  assert.equal(quitCalled, 2, '两个 token 都触发退出回调');
  assert.equal(
    pushed.filter((e) => e.kind === 'display_picker' || e.kind === 'status_picker').length,
    0,
    '/exit 与 /quit 不推送 picker 事件',
  );
});

test('install 未提供 picker options 时只注册 /exit 与 /quit（旧行为兼容）', () => {
  const bridge = new CommandBridge(() => {}, () => {});
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);
  const names = runtime.list(agent).map((d) => d.name).sort();
  assert.deepEqual(names, ['exit', 'quit'], '无 options 时不注册 /display /statusline');
});

test('disposer 注销全部纯 TUI 命令', () => {
  const bridge = new CommandBridge(() => {}, () => {}, bridgeOptions());
  const runtime = fakeRuntime();
  const dispose = bridge.install({ commands: runtime, on: () => () => false }, agent);
  assert.equal(runtime.list(agent).length, 18);
  dispose();
  assert.equal(runtime.list(agent).length, 0, '全部命令注销');
});


test('批 2 B2-D（J8-06）：带参 /permission 仍走官方 execute，提示条包装中文预设名', async () => {
  const executedLines: string[] = [];
  const runtime = fakeRuntime({
    list: () => [{ name: 'permission', description: 'Permission',
      definitionId: CommandDefinitionId('@deepseek-ai/dsh-permission-presets') }],
    async execute(_a, line) {
      executedLines.push(line);
      return {
        commandId: 'cmd-permission',
        result: { kind: 'success', text: 'Preset set to workspace-write' },
      };
    },
  });
  const bridge = new CommandBridge(() => {}, () => {}, bridgeOptions());
  const outcome = await bridge.execute(
    { commands: runtime },
    agent,
    '/permission workspace-write',
  );
  assert.deepEqual(
    executedLines,
    ['/permission workspace-write'],
    '官方 execute 收到原始命令行（命令 audit 不变）',
  );
  assert.deepEqual(outcome, {
    kind: 'executed',
    text: '已切换到 工作区读写（workspace-write）',
    outcome: 'success',
  });
});

test('批 2 B2-D（J8-06）：官方报错原样透传（不翻译）；未映射预设回退裸 value', async () => {
  const runtime = fakeRuntime({
    list: () => [{ name: 'permission', description: 'Permission',
      definitionId: CommandDefinitionId('@deepseek-ai/dsh-permission-presets') }],
    async execute(_a, line) {
      if (line.includes('org-enterprise')) {
        return { commandId: 'c', result: { kind: 'success', text: 'Preset set' } };
      }
      return { commandId: 'c', result: { kind: 'error', text: 'unknown preset' } };
    },
  });
  const bridge = new CommandBridge(() => {}, () => {}, bridgeOptions());
  const err = await bridge.execute({ commands: runtime }, agent, '/permission nope');
  assert.deepEqual(
    err,
    { kind: 'executed', text: 'unknown preset', outcome: 'error' },
    '错误语义不翻译',
  );
  const unmapped = await bridge.execute(
    { commands: runtime },
    agent,
    '/permission org-enterprise',
  );
  assert.equal(
    (unmapped as { text?: string }).text,
    '已切换到 org-enterprise',
    '未映射预设回退官方 value，不编造中文名',
  );
});
