/**
 * fork 接受面（死代码清理后重写）。
 *
 * 历史： 时代本套件钉住 `/fork` picker 浮层与 `applyFork` host 执行；
 * supersede 后 picker 路径 live 不可达（`/fork` 恒走 `forkNow` 原地分支），
 * 按审计建议删除残留 —— picker 控制事件与 `applyFork` 不复存在，
 * contextual `f`（Timeline 选中完成回合）是唯一逐回合 fork 入口，
 * `transitionToFork`（src/index.ts）承接执行。现存合同：
 *
 * `/fork` 经 ctx.commands 动态注册；forkNow 缺失 = 服务不可用
 *   错误文案（不静默）；
 * 带参 `/fork <directive>`：directive 经 forkNow 透传，子会话
 *   composer 以可编辑 ghost 预填（不自动发送 —— Grok 形态为
 *   pending_first_prompt 自动发送，dsh 零 provider 默认的 deliberate
 *   deviation，记录在所属）；
 * - turn → boundary 映射（buildForkPickerPayload：仅已结束回合，
 *   boundary = turn/end 的 inclusive seq，label 为该 turn 用户消息摘要；
 *   rewind picker 控制事件与 fork boundary 推导共用）；
 * - 分支子会话进入会话列表，缺少血缘时按活动时间排序。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

// 本套件断言 zh 基线文案 —— 显式钉住 locale，不受宿主 LANG/LC_ALL 漂移影响。
import { setUiLocale } from '../src/i18n.js';
setUiLocale('zh');

import { SESSION_FORMAT_VERSION, SessionId } from '@deepseek-ai/dsh-session';
import { CommandBridge } from '../src/commands.js';
import type { CommandBridgeOptions, CommandRuntimeLike } from '../src/commands.js';
import { buildForkPickerPayload } from '../src/fork.js';
import { assembleSessionListRows } from '../src/session-picker.js';
import { gatherRows } from './helpers/resume-picker.js';
import { RESYNC_CONTROL_SEQ } from '../src/types.js';
import type { JsonValue } from '../src/types.js';
import type { Agent } from '@deepseek-ai/dsh-agent';

const agent = { id: 'agent-1' } as unknown as Agent;

/** Session Log 事件 fixture（seq 连续；DSH `data` 形状按官方事件）。 */
function ev(seq: number, type: string, data: JsonValue) {
  return { seq, type, data };
}

/** 0.1.2-rc.1-shaped session fixture: the public read surface is snapshotEvents()
 * (Session.events was removed in 0.1.2-rc.1). */
function sessionOf(events: ReturnType<typeof ev>[]) {
  return { header: { id: 'session-src' }, seq: events.length, snapshotEvents: () => events };
}


function fakeRuntime() {
  const registry = new Map<string, { name: string; handler: () => unknown }>();
  return {
    list() {
      return [...registry.values()];
    },
    register(def: { name: string; handler: () => unknown }) {
      registry.set(def.name, def);
      return () => registry.delete(def.name);
    },
    async execute(_a: unknown, line: string) {
      const def = registry.get(line.trim().split(' ')[0]!.slice(1));
      if (def === undefined) return undefined;
      return { commandId: 'cmd', result: await def.handler() };
    },
  } as unknown as CommandRuntimeLike;
}

function bridgeOptions(overrides?: Partial<CommandBridgeOptions>): CommandBridgeOptions {
  return {
    displayPickerEvent: () => ({ seq: 0, kind: 'display_picker', payload: {}, control: true }),
    statusPickerEvent: () => ({ seq: 0, kind: 'status_picker', payload: {}, control: true }),
    screenModeEvent: () => ({ seq: 0, kind: 'screen_mode', payload: {}, control: true }),
    expandEvent: () => ({ seq: 0, kind: 'expand', payload: {}, control: true }),
    // rewind picker 事件（payload 与原 fork_picker 同形）。
    rewindPickerEvent: () => ({
      seq: RESYNC_CONTROL_SEQ,
      kind: 'rewind_picker' as const,
      payload: { sourceSessionId: 'session-src', turns: [] },
      control: true,
    }),
    // `/model` / `/permission` picker 事件（测试用 stub）。
    modelPickerEvent: () => ({ seq: 0, kind: 'model_picker', payload: { stage: 'providers', revision: 1, providers: [], current: {} }, control: true }),
    permissionPickerEvent: () => ({ seq: 0, kind: 'permission_picker', payload: { revision: 1, options: [], currentValue: 'custom' }, control: true }),
    ...overrides,
  };
}

test('/fork 经 registry 注册；forkNow 缺失 = 服务不可用错误（不静默、零事件）', async () => {
  const pushed: Array<{ kind: string; control?: boolean; seq: number; payload: unknown }> = [];
  const bridge = new CommandBridge(
    (e) => pushed.push(e as { kind: string; control?: boolean; seq: number; payload: unknown }),
    () => {},
    bridgeOptions(),
  );
  const runtime = fakeRuntime();
  const dispose = bridge.install({ commands: runtime, on: () => () => false }, agent);

  const names = runtime.list(agent).map((d) => d.name);
  assert.ok(
    names.includes('fork'),
    '/fork is registered into the shared registry',
  );

  const outcome = await bridge.execute({ commands: runtime }, agent, '/fork');
  assert.deepEqual(outcome, { kind: 'executed', text: 'fork 服务不可用', outcome: 'error' });
  assert.equal(
    pushed.find((e) => e.kind === 'fork_picker' || e.kind === 'rewind_picker'),
    undefined,
    'no picker event without the forkNow seam',
  );

  // 注销后命令消失（disposer 契约与其它纯 TUI 命令一致）。
  dispose();
  assert.ok(
    !runtime.list(agent).map((d) => d.name).includes('fork'),
    'the disposer unregisters /fork',
  );
});

test('R3 /fork：forkNow 原地分支（不打开任何 picker 浮层）', async () => {
  const forkNowArgs: Array<string | undefined> = [];
  const pushed: Array<{ kind: string }> = [];
  const bridge = new CommandBridge(
    (e) => pushed.push(e as { kind: string }),
    () => {},
    bridgeOptions({
      forkNow: (directive) => {
        forkNowArgs.push(directive);
        return 'started';
      },
    }),
  );
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  const outcome = await bridge.execute({ commands: runtime }, agent, '/fork');
  assert.deepEqual(outcome, { kind: 'executed', text: '正在创建并进入子分支…', outcome: 'success' });
  assert.deepEqual(forkNowArgs, [undefined], 'forkNow invoked once without a directive');
  assert.equal(pushed.find((e) => e.kind === 'fork_picker'), undefined, 'the fork picker overlay is gone (J5-07)');
});

test('J5-08：`/fork <directive>` 把首提示词透传 forkNow（ghost 预填，不自动发送）', async () => {
  const forkNowArgs: Array<string | undefined> = [];
  const bridge = new CommandBridge(
    () => {},
    () => {},
    bridgeOptions({
      forkNow: (directive) => {
        forkNowArgs.push(directive);
        return 'started';
      },
    }),
  );
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  const outcome = await bridge.execute({ commands: runtime }, agent, '/fork 试试另一个方案');
  assert.deepEqual(outcome, { kind: 'executed', text: '正在创建并进入子分支…', outcome: 'success' });
  assert.deepEqual(forkNowArgs, ['试试另一个方案'], 'the directive rides forkNow verbatim');
});


test('turn→boundary：仅已结束的回合入选，boundary = turn/end 的 inclusive seq', () => {
  const session = sessionOf([
    ev(0, 'user/message', { content: [{ type: 'text', text: '第一问' }] }),
    ev(1, 'turn/start', { turn: 1 }),
    ev(2, 'assistant/message', { content: '答' }),
    ev(3, 'turn/end', { turn: 1, reason: { kind: 'completed' } }),
    ev(4, 'user/message', { content: [{ type: 'text', text: '第二问' }] }),
    ev(5, 'turn/start', { turn: 2 }),
    // turn 2 仍在进行：无 turn/end → 不得入选（OPEN_TURN 结构性避免）。
  ]);
  const payload = buildForkPickerPayload(session);
  assert.deepEqual(
    payload.turns.map((t) => ({ turn: t.turn, boundary: t.boundary })),
    [{ turn: 1, boundary: 3 }],
    'only ended turns, cut at the inclusive turn/end seq',
  );
  assert.equal(payload.turns[0]!.label, '第一问');
  assert.equal(payload.sourceSessionId, 'session-src');
  assert.equal(payload.projectionRevision, 5, 'revision is the last durable Session Log seq');
});

test('turn→boundary：label 取该 turn 用户消息、折行截断；无用户消息回退序号', () => {
  const long = '这是一条特别长的用户消息，用于验证三十二字符截断行为是否生效！！'.repeat(2);
  const session = sessionOf([
    ev(0, 'user/message', { content: [{ type: 'text', text: `前一行\n后一行 ${long}` }] }),
    ev(1, 'turn/start', { turn: 1 }),
    ev(2, 'turn/end', { turn: 1, reason: { kind: 'completed' } }),
    ev(3, 'turn/start', { turn: 2 }),
    ev(4, 'turn/end', { turn: 2, reason: { kind: 'completed' } }),
  ]);
  const payload = buildForkPickerPayload(session);
  const [first, second] = payload.turns;
  assert.ok(first!.label.includes('前一行 后一行'), 'newlines fold into spaces');
  assert.ok(first!.label.endsWith('…'), 'long labels truncate');
  assert.ok(first!.label.length <= 33, `cap 32 + ellipsis, got ${first!.label.length}`);
  assert.match(second!.label, /Turn 2/, 'no user text falls back to the turn number');
});

test('turn→boundary：畸形/缺失字段安全跳过；空会话给出空 turns', () => {
  const session = sessionOf([
    ev(0, 'turn/end', { reason: { kind: 'completed' } }), // 无 turn 序号
    ev(1, 'turn/end', 'garbage'),
  ]);
  assert.deepEqual(buildForkPickerPayload(session).turns, []);
  assert.deepEqual(buildForkPickerPayload(sessionOf([])).turns, []);
  assert.deepEqual(buildForkPickerPayload(null), {
    sourceSessionId: '',
    projectionRevision: 0,
    turns: [],
  });
});

test('rewind and fork labels ignore host injections and identify attachment-only turns', () => {
  const session = sessionOf([
    ev(0, 'user/message', { content: '旧日志里的人类输入' }),
    ev(1, 'user/message', { content: 'Time sampled', source: { kind: 'runtime', key: 'time' } }),
    ev(2, 'turn/end', { turn: 1 }),
    ev(3, 'user/message', { content: [{ type: 'file' }], source: { kind: 'user' } }),
    ev(4, 'turn/end', { turn: 2 }),
  ]);
  assert.deepEqual(buildForkPickerPayload(session).turns, [
    { turn: 1, boundary: 2, label: '旧日志里的人类输入' },
    { turn: 2, boundary: 4, label: '[附件]' },
  ]);
});

test('无血缘信息的分支在会话列表按时间排列，最新在前', async () => {
  const sessions = await gatherRows({
    listPersisted: async () => [
      { version: SESSION_FORMAT_VERSION, id: SessionId('session-src'), createdAt: 1000, isSeeded: false, cwd: '/w' },
      { version: SESSION_FORMAT_VERSION, id: SessionId('session-child'), createdAt: 2000, isSeeded: false, cwd: '/w' },
    ],
    listLive: () => [],
  });
  assert.equal(assembleSessionListRows(sessions)[0]!.sessionId, 'session-child', 'the fork child (newest) is picked first');
});

test('fork and rewind include every turn/end but never a turn still running', () => {
  const reasons = ['completed', 'aborted', 'error', 'blocked', 'max-tokens', 'interrupted', 'forked'];
  const events = reasons.flatMap((kind, i) => [
    ev(2 * i, 'user/message', { content: 'question ' + i }),
    ev(2 * i + 1, 'turn/end', { turn: i + 1, reason: { kind } }),
  ]);
  const payload = buildForkPickerPayload(sessionOf([...events,
    ev(14, 'turn/start', { turn: 8 }),
    ev(15, 'user/message', { content: 'in progress' }),
  ]));
  assert.deepEqual(payload.turns, reasons.map((_, i) => ({
    turn: i + 1, boundary: 2 * i + 1, label: 'question ' + i,
  })));
  assert.equal(payload.projectionRevision, 15);
});

test('an existing rewind child remains available as an ordinary session', async () => {
  const rows = await gatherRows({
    listPersisted: async () => [{
      version: SESSION_FORMAT_VERSION, id: SessionId('legacy'), origin: 'rewind',
      parentSession: SessionId('old-source'), isSeeded: true, createdAt: 1000, cwd: '/w',
    }],
    listLive: () => [],
  });
  assert.equal(rows[0]?.sessionId, 'legacy');
  assert.equal(rows[0]?.parentSession, 'old-source');
});
