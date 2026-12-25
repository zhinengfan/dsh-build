/**
 * TS 侧：
 * `/doctor` 经 registry 注册，handler 推送 `doctor` 控制事件
 *   （payload 携带 host 配置诊断只读快照；终端能力段归 Rust 探测）；
 * - 未提供 `doctorEvent` 时不注册（降级面无此命令）；
 * - `chat_start` 载荷携带会话标题（退出摘要面；可选，缺失缺省）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

// 本套件断言 zh 基线文案 —— 显式钉住 locale（同 commands-bridge 套件）。
import { setUiLocale } from '../src/i18n.js';
setUiLocale('zh');

import { CommandBridge } from '../src/commands.js';
import type { CommandRuntimeLike } from '../src/commands.js';
import { chatStartEvent } from '../src/index.js';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { JsonValue, PresentationEvent } from '../src/types.js';

const agent = { id: 'agent-1' } as unknown as Agent;

function fakeRuntime(): CommandRuntimeLike {
  const registry = new Map<string, { name: string; description: string; handler: () => { kind: 'success' | 'error'; text?: string } | Promise<{ kind: 'success' | 'error'; text?: string }> }>();
  return {
    list(_a: Agent) {
      return [...registry.values()];
    },
    register(def) {
      registry.set(def.name, def);
      return () => registry.delete(def.name);
    },
    async execute(_a: Agent, line: string, _attachments, _signal) {
      const name = line.trim().split(' ')[0]!.slice(1);
      const def = registry.get(name);
      if (def === undefined) return undefined;
      return { commandId: `cmd-${name}`, result: await def.handler() };
    },
  };
}

const baseOptions = {
  displayPickerEvent: () => ({ seq: 0, kind: 'display_picker', payload: {}, control: true }),
  statusPickerEvent: () => ({ seq: 0, kind: 'status_picker', payload: {}, control: true }),
  screenModeEvent: (_mode: 'fullscreen' | 'minimal') => ({ seq: 0, kind: 'screen_mode', payload: {}, control: true }),
  expandEvent: () => ({ seq: 0, kind: 'expand', payload: {}, control: true }),
  rewindPickerEvent: () => ({ seq: 0, kind: 'rewind_picker', payload: {}, control: true }),
  modelPickerEvent: () => ({ seq: 0, kind: 'model_picker', payload: {}, control: true }),
  permissionPickerEvent: () => ({ seq: 0, kind: 'permission_picker', payload: {}, control: true }),
};

test('doctor：注册进 registry，handler 推送 doctor 控制事件（配置诊断快照）', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new CommandBridge((e) => pushed.push(e), () => {}, {
    ...baseOptions,
    doctorEvent: () => ({
      seq: 0,
      kind: 'doctor',
      payload: { config: { language: 'zh', displayPreset: 'default' } } as JsonValue,
      control: true,
    }),
  });
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  const listed = runtime.list(agent).map((cmd) => cmd.name);
  assert.ok(listed.includes('doctor'), 'doctor 在 registry 视图中（DEC-10 动态消费）');

  const result = await bridge.execute({ commands: runtime }, agent, '/doctor');
  // executed 不带 outcome —— 结算臂不再派生裸 ✓，
  // 避免同帧覆盖 Rust 的落地反馈（Fullscreen 指针提示 / Minimal 打印提示）。
  assert.equal(result.kind, 'executed');
  assert.equal(result.kind === 'executed' ? result.outcome : undefined, undefined);
  const doctor = pushed.find((e) => e.kind === 'doctor');
  assert.ok(doctor, 'handler 推送 doctor 控制事件');
  assert.equal(doctor!.control, true);
  const payload = doctor!.payload as { config?: { language?: string; displayPreset?: string } };
  assert.equal(payload.config?.language, 'zh');
  assert.equal(payload.config?.displayPreset, 'default');
});

test('doctor：未提供 doctorEvent 时不注册（降级面无此命令）', () => {
  const bridge = new CommandBridge(() => {}, () => {}, { ...baseOptions });
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);
  const listed = runtime.list(agent).map((cmd) => cmd.name);
  assert.equal(listed.includes('doctor'), false, '无 doctorEvent → 不注册 doctor');
});

test('chat_start 载荷携带会话标题（可选；缺失缺省）', () => {
  const withTitle = chatStartEvent('session-1', '/repo', undefined, undefined, undefined, '修复登录页');
  const titleOf = (event: PresentationEvent): string | undefined =>
    (event.payload as { title?: string } | null)?.title;
  assert.equal(titleOf(withTitle), '修复登录页');

  const withoutTitle = chatStartEvent('session-2', '/repo');
  const record2 = withoutTitle.payload as Record<string, unknown> | null;
  assert.equal(record2 === null || !('title' in record2), true, '无标题不产生空键');

  const emptyTitle = chatStartEvent('session-3', undefined, undefined, undefined, undefined, '');
  const record3 = emptyTitle.payload as Record<string, unknown> | null;
  assert.equal(record3 === null || !('title' in record3), true, '空串标题按缺失处理');
});
