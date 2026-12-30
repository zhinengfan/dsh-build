/**
 * acceptance tests: the command bridge consumes the DSH
 * `ctx.commands` registry — discovery via `list(agent)` (refreshed on
 * `commands/change`), execution via
 * `execute(agent, line, submittedAttachments, signal)` (`dsh-commands`, whose
 * version follows the host pin — 0.1.5-rc.1 when written; the TUI passes an
 * empty attachments array), dsh-build's own `/exit` `/quit` registered into the SAME registry,
 * and resolved commands never reaching the model.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

// 本套件断言 zh 基线文案 —— 显式钉住 locale，不受宿主 LANG/LC_ALL 漂移影响。
import { setUiLocale } from '../src/i18n.js';
setUiLocale('zh');

import { CommandBridge, commandToDto } from '../src/commands.js';
import type { CommandRuntimeLike } from '../src/commands.js';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { JsonValue } from '../src/types.js';
import type { PresentationEvent } from '../src/types.js';

const agent = { id: 'agent-1' } as unknown as Agent;

function fakeRuntime(overrides: Partial<CommandRuntimeLike> = {}): CommandRuntimeLike {
  const registry = new Map<string, Parameters<CommandRuntimeLike['register']>[0]>();
  return {
    list(a) {
      assert.equal(a, agent, 'list scoped to the exact agent');
      return [...registry.values()];
    },
    register(def) {
      registry.set(def.name, def);
      return () => registry.delete(def.name);
    },
    async execute(a, line, images, _signal) {
      assert.equal(a, agent, 'execute scoped to the exact agent');
      assert.deepEqual(images, [], 'TUI has no composer images');
      const name = line.trim().split(' ')[0]!.slice(1);
      const def = registry.get(name);
      if (def === undefined) return undefined;
      const result = await def.handler({ agent: a, rawInput: line.trim().slice(name.length + 1).trim() });
      return { commandId: `cmd-${name}`, result };
    },
    ...overrides,
  };
}

test('execute：已解析命令执行且不进模型；未知命令提示；非命令回落为普通消息', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new CommandBridge((e) => pushed.push(e), () => {});
  let exitRan = false;
  const runtime = fakeRuntime();
  bridge.install(
    {
      commands: runtime,
      on: () => () => false,
    },
    agent,
  );
  runtime.register({
    name: 'exit',
    description: '退出',
    handler: () => {
      exitRan = true;
      return { kind: 'success', text: 'bye' };
    },
  });

  // Resolved: executed, not a message. The handler's own success text is
  // surfaced via `result.text`.
  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/exit'), {
    kind: 'executed',
    text: 'bye',
    outcome: 'success',
  });
  assert.equal(exitRan, true, 'the /exit handler ran through the registry');

  // Unknown: parsed as a command, not executed, not sent to the model.
  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/nope'), { kind: 'unknown' });

  // Not a command (no leading slash): the caller submits it as a message.
  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, 'hello world'), {
    kind: 'not-a-command',
  });
});

test('registry view 推送为 control 事件，commands/change 触发刷新', async () => {
  const pushed: PresentationEvent[] = [];
  let changeListener: (() => void) | null = null;
  const bridge = new CommandBridge((e) => pushed.push(e), () => {});
  const runtime = fakeRuntime();
  runtime.register!({
    name: 'model',
    description: '切换模型',
    handler: () => ({ kind: 'success' as const }),
  });
  bridge.install(
    {
      commands: runtime,
      on: (_name, listener) => {
        changeListener = listener;
        return () => false;
      },
    },
    agent,
  );
  assert.equal(pushed.length, 1, 'initial registry view pushed');
  const first = pushed[0]!.payload as { version: number; commands: unknown[] };
  // install() registers /exit + /quit into the SAME registry, so the initial
  // view carries all three commands (insertion order: model, exit, quit).
  assert.deepEqual(first.commands, [
    { name: 'model', description: '切换模型' },
    { name: 'exit', description: '退出 dsh-build TUI（等价 Ctrl+Q ×2）' },
    { name: 'quit', description: '退出 dsh-build TUI（等价 Ctrl+Q ×2）' },
  ]);
  assert.equal(first.version, 1);

  // A new command appears (plugin mounted) → commands/change → refresh.
  runtime.register!({
    name: 'compact',
    description: '压缩',
    handler: () => ({ kind: 'success' as const }),
  });
  assert.ok(changeListener !== null, 'commands/change listener installed');
  (changeListener as () => void)();
  assert.equal(pushed.length, 2);
  const second = pushed[1]!.payload as { version: number; commands: unknown[] };
  assert.equal(second.version, 2, 'version bumped on refresh');
  assert.deepEqual(
    second.commands.map((c) => (c as { name: string }).name).sort(),
    ['compact', 'exit', 'model', 'quit'],
  );
});

test('/exit 与 /quit 注册进同一 registry 并通过同一路径触发退出回调', async () => {
  let quitCalled = 0;
  const bridge = new CommandBridge(() => {}, () => {
    quitCalled += 1;
  });
  const runtime = fakeRuntime();
  bridge.install(
    {
      commands: runtime,
      on: () => () => false,
    },
    agent,
  );
  const descriptors = runtime.list(agent);
  assert.ok(descriptors.some((d) => d.name === 'exit'), 'exit registered in the shared registry');
  assert.ok(descriptors.some((d) => d.name === 'quit'), 'quit registered in the shared registry');
  await bridge.execute({ commands: runtime }, agent, '/exit');
  await bridge.execute({ commands: runtime }, agent, '/quit');
  assert.equal(quitCalled, 2, 'both TUI quit tokens run via the registry handler');
});

test('commandToDto 只携带 JSON-safe 字段', () => {
  assert.deepEqual(commandToDto({ name: 'x', description: 'd' }), { name: 'x', description: 'd' });
  assert.deepEqual(commandToDto({ name: 'x', description: 'd', input: { hint: 'h' } }), {
    name: 'x',
    description: 'd',
    input: { hint: 'h' },
  });
  // submitBare is only emitted when === true (JSON-safe; old payloads
  // without the field keep the chain behavior on the Rust side).
  assert.deepEqual(
    commandToDto({ name: 'permission', description: '权限', input: { hint: 'preset' }, submitBare: true }),
    { name: 'permission', description: '权限', input: { hint: 'preset' }, submitBare: true },
  );
  assert.deepEqual(
    commandToDto({ name: 'permission', description: '权限', input: { hint: 'preset' } }),
    { name: 'permission', description: '权限', input: { hint: 'preset' } },
    'submitBare absent → not emitted (old payload compatible)'
  );
});

test('/timeline 只发 mode-guarded 控制事件（S4 rework）', async () => {
  let timelineEvents = 0;
  const pushed: PresentationEvent[] = [];
  const noopEvent = (): PresentationEvent => ({
    seq: 0xffffffff,
    kind: 'noop',
    payload: {} as JsonValue,
    control: true,
  });
  const bridge = new CommandBridge(
    (event) => pushed.push(event),
    () => {},
    {
      displayPickerEvent: noopEvent,
      statusPickerEvent: noopEvent,
      screenModeEvent: () => noopEvent(),
      expandEvent: () => noopEvent(),
      rewindPickerEvent: noopEvent,
      modelPickerEvent: noopEvent,
      permissionPickerEvent: noopEvent,
      timelineToggleEvent: () => {
        timelineEvents += 1;
        return {
          seq: 0xffffffff,
          kind: 'timeline_toggle',
          payload: {} as unknown as JsonValue,
          control: true,
        };
      },
    },
  );
  const runtime = fakeRuntime();
  bridge.install(
    {
      commands: runtime,
      on: () => () => false,
    },
    agent,
  );

  const timeline = runtime.list(agent).find((d) => d.name === 'timeline');
  assert.ok(timeline, '/timeline registered in the shared registry');

  // Actual REGISTERED command handler (the official registry path): it only
  // forwards the control request and returns success with NO fabricated text —
  // the Rust model owns the live-mode guard and its visible feedback.
  const registered = await runtime.execute(agent, '/timeline', [] as never, new AbortController().signal);
  assert.equal((registered as { result?: { kind?: string; text?: string } }).result?.kind, 'success');
  assert.equal((registered as { result?: { kind?: string; text?: string } }).result?.text, undefined);
  assert.equal(timelineEvents, 1, 'registered handler forwards exactly one control request');
  const registeredEvent = pushed.at(-1);
  assert.equal(registeredEvent?.kind, 'timeline_toggle');
  assert.deepEqual(registeredEvent?.payload, {});
  assert.equal(registeredEvent?.control, true);
  assert.equal(registeredEvent?.seq, 0xffffffff);

  // Execute interception path: bare forwards one request, no text/outcome
  // claim (TS does not know the live mode).
  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/timeline'), {
    kind: 'executed',
  });
  assert.equal(timelineEvents, 2, 'bare /timeline forwards one control request');
  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/timeline x'), {
    kind: 'executed',
    text: '用法：/timeline',
    outcome: 'error',
  });
  assert.equal(timelineEvents, 2, 'arguments never emit a control request');
});

// `/copy [N]` 带参分流 —— 无参 = 最近 Assistant（
// 语义不变），带 N = 复制第 N 回合全文（copy_request 载荷携带 scope/turn），
// 非法参数给用法提示。零模型动作。
test('/copy 无参/带参/非法参数分流（批 3 J5-12）', async () => {
  const copyRequests: Array<Record<string, unknown>> = [];
  const noopEvent = (): PresentationEvent => ({
    seq: 0xffffffff,
    kind: 'noop',
    payload: {} as JsonValue,
    control: true,
  });
  const bridge = new CommandBridge(
    () => {},
    () => {},
    {
      displayPickerEvent: noopEvent,
      statusPickerEvent: noopEvent,
      screenModeEvent: () => noopEvent(),
      expandEvent: () => noopEvent(),
      rewindPickerEvent: noopEvent,
      modelPickerEvent: noopEvent,
      permissionPickerEvent: noopEvent,
      copyEvent: (turn?: number) => {
        const payload = turn === undefined ? { scope: 'latest-assistant' } : { scope: 'turn', turn };
        copyRequests.push(payload);
        return {
          seq: 0xffffffff,
          kind: 'copy_request',
          payload: payload as unknown as JsonValue,
          control: true,
        };
      },
    },
  );
  const runtime = fakeRuntime();
  bridge.install(
    {
      commands: runtime,
      on: () => () => false,
    },
    agent,
  );

  const copy = runtime.list(agent).find((d) => d.name === 'copy');
  assert.ok(copy, '/copy registered in the shared registry');
  assert.deepEqual((copy as { input?: { hint?: string } }).input, { hint: '[N]' });

  // 无参：最近 Assistant（语义不变）。
  await bridge.execute({ commands: runtime }, agent, '/copy');
  assert.deepEqual(copyRequests, [{ scope: 'latest-assistant' }]);

  // 带参：第 N 回合全文（Rust 投影折取）。
  await bridge.execute({ commands: runtime }, agent, '/copy 3');
  assert.deepEqual(copyRequests[1], { scope: 'turn', turn: 3 });

  // 非法参数：用法提示，零请求。
  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/copy abc'), {
    kind: 'executed',
    text: '用法：/copy [N]（N = 回合号；无参复制最近的助手回复）',
    outcome: 'error',
  });
  assert.equal(copyRequests.length, 2, 'invalid arg never issues a copy request');
});

// 提供 copyTurn 时 `/copy <N>` 改走 TS 投影折取（
// 不再发 copy_request——Rust turn 折取会把技术节点 JSON body 泄漏进剪贴板
//），返回不带 outcome 的 executed（结算空 text 的 command_result 会把
// copy_result / 中性提示覆盖成裸 ✓）。无参与非法参数行为不变。
test('/copy <N> 带参走 TS 投影折取（D-11）', async () => {
  const copyRequests: Array<Record<string, unknown>> = [];
  const turns: number[] = [];
  const noopEvent = (): PresentationEvent => ({
    seq: 0xffffffff,
    kind: 'noop',
    payload: {} as JsonValue,
    control: true,
  });
  const bridge = new CommandBridge(
    () => {},
    () => {},
    {
      displayPickerEvent: noopEvent,
      statusPickerEvent: noopEvent,
      screenModeEvent: () => noopEvent(),
      expandEvent: () => noopEvent(),
      rewindPickerEvent: noopEvent,
      modelPickerEvent: noopEvent,
      permissionPickerEvent: noopEvent,
      copyEvent: (turn?: number) => {
        copyRequests.push(turn === undefined ? { scope: 'latest-assistant' } : { scope: 'turn', turn });
        return noopEvent();
      },
      copyTurn: (turn: number) => {
        turns.push(turn);
      },
    },
  );
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  // 带参：TS 折取，零 copy_request，无 settle outcome。
  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/copy 2'), { kind: 'executed' });
  assert.deepEqual(turns, [2]);
  assert.deepEqual(copyRequests, []);

  // 无参：仍走 copy_request（最近 Assistant， 语义不变）。
  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/copy'), {
    kind: 'executed',
    outcome: 'success',
  });
  assert.deepEqual(copyRequests, [{ scope: 'latest-assistant' }]);
});

// `/tasks` 注册进共享 registry；Minimal 无 Ctrl+G，
// slash 命令是可发现入口。handler 推送 `tasks_pane_open` 控制事件（Rust 按
// 模式分流：Minimal 只读浮层 / Fullscreen 与 Ctrl+G 同义）。
test('/team registers into the registry and pushes tasks_pane_open', async () => {
  const pushed: PresentationEvent[] = [];
  const noopEvent = (): PresentationEvent => ({
    seq: 0xffffffff,
    kind: 'tasks_pane_open',
    payload: {} as JsonValue,
    control: true,
  });
  const bridge = new CommandBridge((e) => pushed.push(e), () => {}, {
    displayPickerEvent: noopEvent,
    statusPickerEvent: noopEvent,
    screenModeEvent: () => noopEvent(),
    expandEvent: () => noopEvent(),
    rewindPickerEvent: noopEvent,
    modelPickerEvent: noopEvent,
    permissionPickerEvent: noopEvent,
    tasksEvent: noopEvent,
  });
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  const tasks = runtime.list(agent).find((d) => d.name === 'team');
  assert.ok(tasks, '/team registered in the shared registry');
  assert.equal(tasks.input, undefined);
  for (const text of ['/team on', '/team off']) {
    const result = await bridge.execute({ commands: runtime }, agent, text);
    assert.equal(result.kind, 'executed');
    assert.equal(result.outcome, 'error');
  }
  assert.equal(pushed.filter(event => event.kind === 'tasks_pane_open').length, 0);

  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/team'), {
    kind: 'executed',
    outcome: 'success',
  });
  const open = pushed.find((e) => e.kind === 'tasks_pane_open');
  assert.ok(open, 'tasks_pane_open control event pushed');
});

// 缺陷修复 （取证）：直启 boot 顺序模拟 —— install 的
// 首次 registry 视图推送发生在 tuiReady 之前，被 ready 门控丢弃（菜单零候
// 选）；就绪后补发一次 `refresh()`，菜单拿到候选。钉住「先到被门控丢弃、
// ready 后补发可达」的时序合同（index.ts 直启分支在 startTui 后即调 refresh）。
test('direct-start boot order: install-time view gated before tuiReady, post-ready refresh delivers candidates', () => {
  const tuiReady = { value: false };
  const delivered: PresentationEvent[] = [];
  const noopEvent = (): PresentationEvent => ({
    seq: 0xffffffff,
    kind: 'display_picker',
    payload: {} as JsonValue,
    control: true,
  });
  const bridge = new CommandBridge(
    (e) => {
      // 与 index.ts 单一 control 推出口同款门控。
      if (!tuiReady.value) return;
      delivered.push(e);
    },
    () => {},
    {
      displayPickerEvent: noopEvent,
      statusPickerEvent: noopEvent,
      screenModeEvent: () => noopEvent(),
      expandEvent: () => noopEvent(),
      rewindPickerEvent: noopEvent,
      modelPickerEvent: noopEvent,
      permissionPickerEvent: noopEvent,
    },
  );
  const runtime = fakeRuntime();
  runtime.register({ name: 'model', description: '模型', handler: () => ({ kind: 'success' }) });

  // boot 顺序①：install 在 tuiReady 之前（直启 bootstrap 早期）—— 首次
  // refresh 的 `commands` 视图被门控丢弃，Rust 侧菜单无候选。
  bridge.install({ commands: runtime, on: () => () => false }, agent);
  assert.equal(
    delivered.filter((e) => e.kind === 'commands').length,
    0,
    'gated: install-time registry view dropped before tuiReady',
  );

  // boot 顺序②：startTui 之后 tuiReady=true，index.ts 补发一次 registry
  // 快照 —— 菜单候选到达（含 dsh-build 自注册命令与宿主命令）。
  tuiReady.value = true;
  bridge.refresh({ commands: runtime }, agent);
  const views = delivered.filter((e) => e.kind === 'commands');
  assert.equal(views.length, 1, 'exactly one post-ready registry view');
  const names = (views[0]!.payload as { commands: Array<{ name: string }> }).commands.map(
    (c) => c.name,
  );
  assert.ok(names.includes('exit'), 'dsh-build /exit in the view');
  assert.ok(names.includes('model'), 'host-registered command in the view');
});

// `/doctor` 拦截 —— doctor 控制事件在此推送、
// execute 返回不带 outcome 的 executed（零结算 command_result）。此前官方
// execute 结算 `{kind:'success'}` 派生裸 ✓，同帧覆盖 Rust 的落地反馈
// （Fullscreen 指针提示 / Minimal 报告打印提示）—— FS- 根因。
test('/doctor 拦截：推 doctor 控制事件且无结算 outcome（G-F3）', async () => {
  const doctorEvents: number[] = [];
  const noopEvent = (): PresentationEvent => ({
    seq: 0xffffffff,
    kind: 'doctor',
    payload: {} as JsonValue,
    control: true,
  });
  const bridge = new CommandBridge(
    () => {},
    () => {},
    {
      displayPickerEvent: noopEvent,
      statusPickerEvent: noopEvent,
      screenModeEvent: () => noopEvent(),
      expandEvent: () => noopEvent(),
      rewindPickerEvent: () => noopEvent(),
      modelPickerEvent: () => noopEvent(),
      permissionPickerEvent: () => noopEvent(),
      doctorEvent: () => {
        doctorEvents.push(1);
        return noopEvent();
      },
    },
  );
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/doctor'), { kind: 'executed' });
  assert.deepEqual(doctorEvents, [1], 'doctor control event pushed exactly once');
});

// 同族：`/transcript` 拦截 —— 结算臂「已请求全量转写」不再覆盖 Rust
// 的落地反馈（Fullscreen「时间线即全量历史」/ Minimal 打印态提示）。
test('/transcript 拦截：推 transcript 控制事件且无结算 outcome（G-F3）', async () => {
  const transcriptEvents: number[] = [];
  const noopEvent = (): PresentationEvent => ({
    seq: 0xffffffff,
    kind: 'transcript_request',
    payload: {} as JsonValue,
    control: true,
  });
  const bridge = new CommandBridge(
    () => {},
    () => {},
    {
      displayPickerEvent: noopEvent,
      statusPickerEvent: noopEvent,
      screenModeEvent: () => noopEvent(),
      expandEvent: () => noopEvent(),
      rewindPickerEvent: () => noopEvent(),
      modelPickerEvent: () => noopEvent(),
      permissionPickerEvent: () => noopEvent(),
      transcriptEvent: () => {
        transcriptEvents.push(1);
        return noopEvent();
      },
    },
  );
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/transcript'), { kind: 'executed' });
  assert.deepEqual(transcriptEvents, [1], 'transcript control event pushed exactly once');
});

// `/fork` 的 submitBare 走 overlay —— 宿主
// normalizeDefinition 剥掉 register 上的未知字段，视图层必须自带 submitBare
// 裸装饰，菜单 Enter 才会即时提交裸 token（否则链式悬挂成迟到的补执行）。
test('/fork 视图带 submitBare 裸装饰（G-F1 overlay）', () => {
  const views: Array<{ name: string; submitBare?: boolean }[]> = [];
  const noopEvent = (): PresentationEvent => ({
    seq: 0xffffffff,
    kind: 'noop',
    payload: {} as JsonValue,
    control: true,
  });
  const bridge = new CommandBridge(
    (e) => {
      if (e.kind === 'commands') {
        const payload = e.payload as { commands: { name: string; submitBare?: boolean }[] };
        views.push(payload.commands.filter((cmd) => cmd.name === 'fork'));
      }
    },
    () => {},
    {
      displayPickerEvent: noopEvent,
      statusPickerEvent: noopEvent,
      screenModeEvent: () => noopEvent(),
      expandEvent: () => noopEvent(),
      rewindPickerEvent: () => noopEvent(),
      modelPickerEvent: () => noopEvent(),
      permissionPickerEvent: () => noopEvent(),
      forkNow: () => 'started',
    },
  );
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);
  // install() 末尾 refresh 一次；再显式 refresh 一次，两批视图都必须带裸装饰。
  bridge.refresh({ commands: runtime }, agent);
  assert.equal(views.length, 2);
  for (const batch of views) {
    assert.equal(batch.length, 1, '/fork present in the registry view');
    assert.equal(batch[0]!.submitBare, true, '/fork carries the submitBare decoration');
  }
});

// 行为面：裸 `/fork` 经 execute 拦截即时 forkNow（携带 undefined
// directive），并带「创建中」成功反馈 —— 补执行/迟到 fork 的 TS 侧入口不变，
// 只是菜单链不再悬挂。
test('/fork 无参拦截：forkNow(undefined) + 创建中反馈（既有语义不变）', async () => {
  const forkCalls: (string | undefined)[] = [];
  const noopEvent = (): PresentationEvent => ({
    seq: 0xffffffff,
    kind: 'noop',
    payload: {} as JsonValue,
    control: true,
  });
  const bridge = new CommandBridge(
    () => {},
    () => {},
    {
      displayPickerEvent: noopEvent,
      statusPickerEvent: noopEvent,
      screenModeEvent: () => noopEvent(),
      expandEvent: () => noopEvent(),
      rewindPickerEvent: () => noopEvent(),
      modelPickerEvent: () => noopEvent(),
      permissionPickerEvent: () => noopEvent(),
      forkNow: (directive?: string) => {
        forkCalls.push(directive);
        return 'started' as const;
      },
    },
  );
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);

  const outcome = await bridge.execute({ commands: runtime }, agent, '/fork');
  assert.equal(outcome.kind, 'executed');
  assert.equal(outcome.kind === 'executed' ? outcome.outcome : undefined, 'success');
  assert.deepEqual(forkCalls, [undefined]);
});

test('/queue on an empty queue reports inline instead of opening an empty panel', async () => {
  const pushed: PresentationEvent[] = [];
  let queueEventCalls = 0;
  const bridge = new CommandBridge(
    (event) => pushed.push(event),
    () => {},
    {
      displayPickerEvent: () => ({ seq: 0xffffffff, kind: 'display_picker', payload: {} as JsonValue, control: true }),
      statusPickerEvent: () => ({ seq: 0xffffffff, kind: 'status_picker', payload: {} as JsonValue, control: true }),
      screenModeEvent: () => ({ seq: 0xffffffff, kind: 'screen_mode', payload: {} as JsonValue, control: true }),
      expandEvent: () => ({ seq: 0xffffffff, kind: 'expand', payload: {} as JsonValue, control: true }),
      rewindPickerEvent: () => ({ seq: 0xffffffff, kind: 'rewind_picker', payload: {} as JsonValue, control: true }),
      modelPickerEvent: () => ({ seq: 0xffffffff, kind: 'model_picker', payload: {} as JsonValue, control: true }),
      permissionPickerEvent: () => ({ seq: 0xffffffff, kind: 'permission_picker', payload: {} as JsonValue, control: true }),
      // An empty queue has no event to open.
      queueEvent: () => {
        queueEventCalls += 1;
        return undefined;
      },
    },
  );
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);
  const before = pushed.length;
  assert.deepEqual(await bridge.execute({ commands: runtime }, agent, '/queue'), {
    kind: 'executed',
    text: '当前没有排队消息',
    outcome: 'error',
  });
  assert.equal(queueEventCalls, 1, 'the snapshot is consulted exactly once');
  assert.equal(pushed.length, before, 'no empty queue panel is opened');
});

test('/queue with pending rows still opens the panel', async () => {
  const pushed: PresentationEvent[] = [];
  const bridge = new CommandBridge(
    (event) => pushed.push(event),
    () => {},
    {
      displayPickerEvent: () => ({ seq: 0xffffffff, kind: 'display_picker', payload: {} as JsonValue, control: true }),
      statusPickerEvent: () => ({ seq: 0xffffffff, kind: 'status_picker', payload: {} as JsonValue, control: true }),
      screenModeEvent: () => ({ seq: 0xffffffff, kind: 'screen_mode', payload: {} as JsonValue, control: true }),
      expandEvent: () => ({ seq: 0xffffffff, kind: 'expand', payload: {} as JsonValue, control: true }),
      rewindPickerEvent: () => ({ seq: 0xffffffff, kind: 'rewind_picker', payload: {} as JsonValue, control: true }),
      modelPickerEvent: () => ({ seq: 0xffffffff, kind: 'model_picker', payload: {} as JsonValue, control: true }),
      permissionPickerEvent: () => ({ seq: 0xffffffff, kind: 'permission_picker', payload: {} as JsonValue, control: true }),
      queueEvent: () => ({
        seq: 0xffffffff,
        kind: 'submission_queue_open',
        payload: { items: [{ id: 'q1' }] } as unknown as JsonValue,
        control: true,
      }),
    },
  );
  const runtime = fakeRuntime();
  bridge.install({ commands: runtime, on: () => () => false }, agent);
  assert.deepEqual(
    await bridge.execute({ commands: runtime }, agent, '/queue'),
    { kind: 'executed', outcome: 'success' },
    'the panel is the feedback; opening adds no toast',
  );
  assert.equal(
    pushed.some((event) => event.kind === 'submission_queue_open'),
    true,
    'the real queue panel opens',
  );
});

test('a drawer uses live host commands and rejects registered main-window actions before execution', async () => {
  let exits = 0;
  const noopEvent = (): PresentationEvent => ({ seq: 0xffffffff, kind: 'unused', payload: {}, control: true });
  const bridge = new CommandBridge(() => {}, () => { exits++; }, {
    sidePane: true,
    displayPickerEvent: noopEvent, statusPickerEvent: noopEvent, screenModeEvent: noopEvent,
    expandEvent: noopEvent, rewindPickerEvent: noopEvent, modelPickerEvent: noopEvent,
    permissionPickerEvent: noopEvent, timelineToggleEvent: noopEvent,
    openSide: () => assert.fail('nested drawer'), newSession: async () => assert.fail('main session replaced'),
  });
  const commands = fakeRuntime();
  const dispose = bridge.install({ commands, skills: { list: async () => [], get: async () => undefined }, workingDirectory: { ensure: async () => '/workspace' }, on: () => () => false }, agent);
  for (const name of ['quit', 'exit', 'new', 'clear', 'undo', 'rewind', 'display', 'status', 'timeline']) {
    assert.match((await bridge.firstSideCommandError(commands, agent, '/' + name)) ?? '', /主窗口/);
    assert.match(JSON.stringify(await bridge.execute({ commands }, agent, '/' + name)), /主窗口/);
  }
  assert.equal(exits, 0);
  assert.equal(await bridge.firstSideCommandError(commands, agent, '/model'), undefined);
  const remove = commands.register({ name: 'dynamic', description: 'agent command', handler: () => ({ kind: 'success', text: 'child result' }) });
  assert.match(await bridge.firstSideCommandError(commands, agent, '/dynamic value') ?? '', /主窗口/);
  assert.match(JSON.stringify(await bridge.execute({ commands }, agent, '/dynamic value')), /主窗口/);
  const sideNames = bridge.catalog(commands, agent, true).map(cmd => cmd.name);
  for (const name of ['btw', 'side close', 'btw close', 'btw new', 'model', 'effort']) assert.ok(sideNames.includes(name));
  assert.ok(!sideNames.includes('side hide'));
  for (const name of ['dynamic', 'quit', 'timeline', 'display', 'new', 'expand']) assert.ok(!sideNames.includes(name));
  remove();
  assert.match((await bridge.firstSideCommandError(commands, agent, '/dynamic')) ?? '', /未知命令/);
  assert.deepEqual(await bridge.execute({ commands }, agent, '/tmp/example'), { kind: 'not-a-command' });
  dispose();
});
