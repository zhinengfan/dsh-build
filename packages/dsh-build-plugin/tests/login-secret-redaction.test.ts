/**
 * 出站字符串一律脱敏（secret-channel- / 反例的修复）。
 *
 * 背景： 对抗式找到两类反例——
 * ****：flow 在拿到 secret 答案后抛含明文/后缀的异常，桥把异常原文
 *   送进 logger + `closed` 帧 + `command_result` 三处；
 * ****：flow 把同一答案塞进同一 flow 的下一条 notice/prompt 元数据
 *   （message/url/code、message/placeholder、options[].label/description），
 *   桥原样进帧。
 *
 * 修复`answer` 把明文与其全部 ≥4 字后缀登记进本次尝试的
 * 脱敏集合；桥的**每一个出站字符串**（帧字段、`command_result`、logger
 * 最终串）都过 redact——长模式优先，替换为固定标记 `•••`。集合只在本次
 * 尝试有效：结算终态 / `dispose()` 清空，不跨尝试、不持久。
 *
 * 已知例外（spec 点名）：select 的 `options[].id` 不脱敏、其答案也不登记
 * —— id 是回传合同值（Rust 原样回传，脱敏会改写回传值、破坏选择回路）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Logger } from '@deepseek-ai/cordis';
import { AuthorizationDeclinedError } from '@deepseek-ai/dsh-authorization';

import { setUiLocale, t } from '../src/i18n.js';
import { loginRowId, loginRowFromRowId } from '../src/login.js';
import { LoginBridge } from '../src/login-bridge.js';
import type { LoginBeginAuthorizationSeam, LoginBeginRequest, LoginInteraction } from '../src/login-bridge.js';
import { CommandBridge } from '../src/commands.js';
import type { PresentationEvent } from '../src/types.js';

setUiLocale('zh');

const FLOW_KEY = 'llm-pi-ai/zhipu';
const ROW_ID = loginRowId({ provider: 'zhipu', source: 'llm-pi-ai', refOrKey: 'zhipu', method: 'oauth' });

/** 固定脱敏标记（与 login-bridge.ts 的常量同一语义）。 */
const MARKER = '•••';

type Listener = (...args: unknown[]) => void;

interface World {
  run: ((interaction: LoginInteraction, key: string) => Promise<void>) | null;
  attempts: Array<Record<string, unknown> & { phase?: string }>;
  results: Array<{ text: string; outcome?: string }>;
  logger: Logger & { lines: string[] };
  bridge: LoginBridge;
  createBridge(revision: number): LoginBridge;
  selectRow(): Promise<void>;
  waitForPrompting(): Promise<void>;
  waitForWaitingBrowser(): Promise<void>;
  waitForClosed(): Promise<void>;
  /** 全部出站面拼接（login_attempt 帧载荷 + command_result + logger）。 */
  surface(): string;
}

function recordingLogger(): Logger & { lines: string[] } {
  const lines: string[] = [];
  const push = (message: string) => lines.push(message);
  return { lines, info: push, warn: push, error: push, debug: push } as never;
}

const sleep = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));

async function waitFor(condition: () => boolean, ms = 1000): Promise<void> {
  const start = Date.now();
  while (!condition()) {
    if (Date.now() - start > ms) throw new Error('waitFor: condition not met in time');
    await sleep(5);
  }
}

function makeWorld(options: { flowKeys?: readonly string[]; onControl?: (event: PresentationEvent) => void } = {}): World {
  const listeners = new Map<string, Listener[]>();
  const fire = (event: string, ...args: unknown[]): void => {
    for (const listener of listeners.get(event) ?? []) listener(...args);
  };
  const records = new Map<string, boolean>();
  const logger = recordingLogger();
  const events: Array<Record<string, unknown> & { phase?: string }> = [];
  const results: Array<{ text: string; outcome?: string }> = [];
  const worldRef: { world: World | null } = { world: null };

  const auth = {
    beginCalls: [] as LoginBeginRequest[],
    cancelCalls: [] as string[],
    inFlight: new Set<string>(),
    async begin(request: LoginBeginRequest) {
      auth.beginCalls.push(request);
      auth.inFlight.add(request.key);
      let status: 'authorized' | 'cancelled' = 'authorized';
      try {
        if (worldRef.world!.run !== null) await worldRef.world!.run(request.interaction, request.key);
      } catch (error) {
        if (error instanceof AuthorizationDeclinedError) {
          status = 'cancelled';
        } else {
          auth.inFlight.delete(request.key);
          fire('authorization/settled', request.key, 'failed');
          throw error;
        }
      }
      auth.inFlight.delete(request.key);
      fire('authorization/settled', request.key, status);
      return { status };
    },
    cancel(key: string) {
      auth.cancelCalls.push(key);
    },
    list() {
      return (options.flowKeys ?? [FLOW_KEY]).map((key) => ({
        key, label: key.split('/')[1]!, methods: [{ id: 'oauth', label: 'Browser sign-in' }],
      })).map((entry) => ({
        ...entry,
        inFlight: auth.inFlight.has(entry.key),
      }));
    },
  };

  const createBridge = (revision: number): LoginBridge => new LoginBridge(
    {
      pushControl: (event) => {
        events.push(event.payload as never);
        options.onControl?.(event);
      },
      pushResult: (text, outcome) => results.push({ text, outcome }),
      resolveRow: (id) => loginRowFromRowId(id) ?? undefined,
      authorization: auth,
      credentials: { describeRecord: async (key: string) => ({ configured: records.get(key) === true }) },
      logger,
      onSettled: (listener) => {
        const list = listeners.get('authorization/settled') ?? [];
        list.push(listener as Listener);
        listeners.set('authorization/settled', list);
        return () => {};
      },
      onRecordUpdated: (listener) => {
        const list = listeners.get('credentials/record-updated') ?? [];
        list.push(listener as Listener);
        listeners.set('credentials/record-updated', list);
        return () => {};
      },
      settledWaitMs: 30,
    },
    revision,
  );
  const bridge = createBridge(0);

  const world: World = {
    run: null,
    attempts: events,
    results,
    logger,
    bridge,
    createBridge,
    async selectRow(): Promise<void> {
      assert.equal(bridge.begin(ROW_ID), 'started');
      await waitFor(() => auth.beginCalls.length >= 1);
    },
    async waitForPrompting(): Promise<void> {
      await waitFor(() => events.some((p) => p.phase === 'prompting'));
    },
    async waitForWaitingBrowser(): Promise<void> {
      await waitFor(() => events.some((p) => p.phase === 'waiting_browser'));
    },
    async waitForClosed(): Promise<void> {
      await waitFor(() => events.some((p) => p.phase === 'closed'));
    },
    surface(): string {
      return JSON.stringify({ attempts: events, results, logs: logger.lines });
    },
  };
  worldRef.world = world;
  return world;
}

/**
 * 判据：surface 不含明文与其**任何长度 ≥ 4 的后缀**（含完整值本身，
 * start = 0）。修复前该断言在 / 反例上红。
 */
function assertClean(surface: string, secret: string, label: string): void {
  for (let start = 0; start + 4 <= secret.length; start++) {
    const fragment = secret.slice(start);
    assert.ok(!surface.includes(fragment), `${label}: 泄漏片段 ${JSON.stringify(fragment)}`);
  }
}

/**
 * 桥的脱敏集合计数（只读诊断面；修复前的实现没有该 getter → 记 0，让
 * 「登记/清空」断言在原实现上同样红/可运行，而不是编译失败）。
 */
function redactionCount(bridge: LoginBridge): number {
  return (bridge as unknown as { redactionCount?: number }).redactionCount ?? 0;
}


test('F1① flow 抛含完整明文的异常：login_attempt/command_result/logger 三出口干净，文案可读', async () => {
  const world = makeWorld();
  const secret = 'sk-fixture-3';
  world.run = async (interaction) => {
    const value = await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' });
    throw new Error(`Rejected credential ${value}`);
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.answer(secret);
  assert.ok(redactionCount(world.bridge) >= 1, '前置：answer 即把明文及其后缀登记进本次尝试的脱敏集合');
  await world.waitForClosed();
  await sleep(20);
  assert.equal(redactionCount(world.bridge), 0, '结算终态清空登记集合');
  assertClean(world.attempts.length === 0 ? '' : JSON.stringify(world.attempts), secret, 'login_attempt 帧');
  assertClean(JSON.stringify(world.results), secret, 'command_result');
  assertClean(JSON.stringify(world.logger.lines), secret, 'logger');
  // 可读性：不是把整条消息吞成空 —— 失败前缀与固定标记都在。
  const settled = world.attempts.find((p) => p.phase === 'closed')!.settled as { message: string };
  assert.ok(settled.message.startsWith('登录尝试失败：'), '失败文案保留可读前缀');
  assert.ok(settled.message.includes(MARKER), '明文位置替换为固定标记（非整条吞掉）');
  assert.equal(world.results.at(-1)!.text, settled.message, 'command_result 与 settled 帧同文案');
});

test('F1② flow 抛只含 6 字后缀的异常：三出口同样干净（后缀模式覆盖）', async () => {
  const world = makeWorld();
  const secret = 'sk-fixture-3';
  world.run = async (interaction) => {
    const value = await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' });
    throw new Error(`Rejected credential suffix ${value.slice(-6)}`);
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.answer(secret);
  await world.waitForClosed();
  await sleep(20);
  assertClean(world.surface(), secret, '全出站面（含全部 ≥4 字后缀）');
  const settled = world.attempts.find((p) => p.phase === 'closed')!.settled as { message: string };
  assert.ok(settled.message.startsWith('登录尝试失败：'), '失败文案保留可读前缀');
  assert.ok(settled.message.includes(MARKER), '后缀位置替换为固定标记');
});


test('F3③ 同 flow 的下一条 notice：message/url/code 全部脱敏且可读', async () => {
  const world = makeWorld();
  const secret = 'sk-fixture-3';
  world.run = async (interaction) => {
    const value = await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' });
    interaction.notify({ message: `Received ${value}`, url: `https://x.invalid/?k=${value}`, code: value });
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.answer(secret);
  await world.waitForWaitingBrowser();
  const waiting = world.attempts.find((p) => p.phase === 'waiting_browser')!;
  const browser = waiting.browser as { message: string; url: string; code: string };
  assert.equal(browser.message, `Received ${MARKER}`, 'message 脱敏且保留可读前缀');
  assert.equal(browser.url, `https://x.invalid/?k=${MARKER}`, 'url 脱敏且保留可读前缀');
  assert.equal(browser.code, MARKER, 'code 脱敏');
  await world.waitForClosed();
  await sleep(20);
  assertClean(world.surface(), secret, '全出站面');
});

test('F3④-1 下一条 select prompt：message/label/description 脱敏；id 原样回传（已知例外）', async () => {
  const world = makeWorld();
  const secret = 'sk-fixture-3';
  world.run = async (interaction) => {
    const value = await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' });
    const chosen = await interaction.prompt({
      kind: 'select',
      message: `Confirm ${value}`,
      options: [{ id: 'ok', label: value, description: value }],
    });
    if (chosen !== 'ok') throw new Error(`unexpected selection ${chosen}`);
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.answer(secret);
  await waitFor(() => world.attempts.filter((p) => p.phase === 'prompting').length >= 2);
  const prompting = world.attempts.filter((p) => p.phase === 'prompting')[1]!;
  const select = prompting.prompt as {
    kind: string;
    message: string;
    options: Array<{ id: string; label: string; description?: string }>;
  };
  assert.equal(select.kind, 'select');
  assert.equal(select.message, `Confirm ${MARKER}`, 'message 脱敏且保留可读前缀');
  // 已知例外（spec 点名）：id 是回传合同值 —— 不脱敏；label/description 是
  // 纯展示面 —— 必须脱敏。
  assert.equal(select.options[0]!.id, 'ok', 'option.id 原样（回传合同）');
  assert.equal(select.options[0]!.label, MARKER, 'label 脱敏');
  assert.equal(select.options[0]!.description, MARKER, 'description 脱敏');
  world.bridge.answer('ok');
  await world.waitForClosed();
  await sleep(20);
  assert.equal(
    (world.attempts.find((p) => p.phase === 'closed')!.settled as { outcome: string }).outcome,
    'authorized',
    'id 原样回传使 select 流程照常走通',
  );
  assertClean(world.surface(), secret, '全出站面');
});

test('F3④-2 下一条 text prompt：message/placeholder 脱敏且可读', async () => {
  const world = makeWorld();
  const secret = 'sk-fixture-3';
  world.run = async (interaction) => {
    const value = await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' });
    await interaction.prompt({ kind: 'text', message: `Confirm ${value}`, placeholder: value });
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.answer(secret);
  await waitFor(() => world.attempts.filter((p) => p.phase === 'prompting').length >= 2);
  const prompting = world.attempts.filter((p) => p.phase === 'prompting')[1]!;
  const text = prompting.prompt as { kind: string; message: string; placeholder?: string };
  assert.equal(text.kind, 'text');
  assert.equal(text.message, `Confirm ${MARKER}`, 'message 脱敏且保留可读前缀');
  assert.equal(text.placeholder, MARKER, 'placeholder 脱敏');
  world.bridge.answer('done');
  await world.waitForClosed();
  await sleep(20);
  assertClean(world.surface(), secret, '全出站面');
});


test('作用域：第二次尝试不受第一次登记影响（其它明文原样呈现），自身明文照常脱敏', async () => {
  const first = 'sk-fixture-2';
  const second = 'sk-fixture-1';
  // 第一次尝试：答 first 并结算（登记集合随结算终态清空）。
  const world1 = makeWorld();
  world1.run = async (interaction) => {
    await interaction.prompt({ kind: 'secret', message: 'first attempt' });
  };
  await world1.selectRow();
  await world1.waitForPrompting();
  world1.bridge.answer(first);
  await world1.waitForClosed();
  assert.equal(redactionCount(world1.bridge), 0, '结算终态清空');
  // 第二次尝试（新实例，同一次会话的后续尝试）：flow 恶意携带第一次的明文，
  // 同时答入自己的明文 —— 第一次的登记不得跨尝试生效，第二次的照常脱敏。
  const world2 = makeWorld();
  world2.run = async (interaction) => {
    const value = await interaction.prompt({ kind: 'secret', message: 'second attempt' });
    interaction.notify({ message: `carried ${first}`, code: value });
  };
  await world2.selectRow();
  await world2.waitForPrompting();
  world2.bridge.answer(second);
  await world2.waitForWaitingBrowser();
  const browser = world2.attempts.find((p) => p.phase === 'waiting_browser')!.browser as {
    message: string;
    code: string;
  };
  assert.equal(browser.message, `carried ${first}`, '第一次尝试的明文不再被脱敏（集合不跨尝试）');
  assert.equal(browser.code, MARKER, '第二次尝试自己的明文照常脱敏');
  await world2.waitForClosed();
  await sleep(20);
  assertClean(world2.surface(), second, '第二次尝试全出站面（自己的明文零出现）');
});

test('W20 redaction scope is per attempt: one CommandBridge/session, different flows only redact their own plaintext', async () => {
  const first = 'W20_FIRST_SECRET_X1Y2Z3A4';
  const second = 'W20_SECOND_SECRET_B7Q8N9T0';
  const secondKey = 'llm-pi-ai/anthropic';
  const secondRow = loginRowId({ provider: 'anthropic', source: 'llm-pi-ai', refOrKey: 'anthropic', method: 'oauth' });
  let commandBridge!: CommandBridge;
  const world = makeWorld({
    flowKeys: [FLOW_KEY, secondKey],
    onControl: (event) => commandBridge.advanceLoginRevision(event),
  });
  const received: Array<{ key: string; value: string }> = [];
  const flows = new Map<string, (interaction: LoginInteraction) => Promise<void>>([
    [FLOW_KEY, async (interaction) => {
      const value = await interaction.prompt({ kind: 'secret', message: 'First flow' });
      received.push({ key: FLOW_KEY, value });
      interaction.notify({ message: `first ${value}`, code: value });
    }],
    [secondKey, async (interaction) => {
      const value = await interaction.prompt({ kind: 'secret', message: 'Second flow' });
      received.push({ key: secondKey, value });
      // The fixture explicitly gives this DIFFERENT flow the old synthetic
      // string. It does not obtain it from the bridge or another flow's answer.
      // This pins the filter boundary; it is not proof of cross-flow safety.
      interaction.notify({ message: `externally supplied ${first}; current ${value}`, code: value });
    }],
  ]);
  world.run = (interaction, key) => flows.get(key)!(interaction);
  const unusedPicker = (): never => assert.fail('this boundary test only enters login attempts');
  commandBridge = new CommandBridge(() => {}, () => {}, {
    displayPickerEvent: unusedPicker,
    statusPickerEvent: unusedPicker,
    screenModeEvent: unusedPicker,
    expandEvent: unusedPicker,
    rewindPickerEvent: unusedPicker,
    modelPickerEvent: unusedPicker,
    permissionPickerEvent: unusedPicker,
    loginBegin: (rowId) => {
      const predecessor = commandBridge.loginBridge;
      if (predecessor !== null) {
        predecessor.mute();
        world.bridge = world.createBridge(commandBridge.loginRevision);
      }
      commandBridge.loginBridge = world.bridge;
      return world.bridge.begin(rowId);
    },
  });
  const session = { id: 'same-w20-session', commandBridge };
  assert.equal(session.commandBridge.loginBegin!(ROW_ID), 'started');
  const firstBridge = world.bridge;
  await world.waitForPrompting();
  firstBridge.answer(first);
  await world.waitForClosed();
  assertClean(world.surface(), first, 'first flow exits');
  assert.equal(redactionCount(firstBridge), 0);
  const framesBeforeReuse = world.attempts.length;
  assert.equal(firstBridge.begin(secondRow), 'unsupported', 'one LoginBridge cannot be reused for a second attempt');
  firstBridge.answer('late answer');
  await sleep(0);
  assert.equal(world.attempts.length, framesBeforeReuse, 'old bridge reuse / late answer emits no second frame');

  const frameStart = world.attempts.length;
  const resultStart = world.results.length;
  const logStart = world.logger.lines.length;
  const revisionBefore = commandBridge.loginRevision;
  assert.equal(session.commandBridge.loginBegin!(secondRow), 'started');
  assert.equal(session.commandBridge, commandBridge, 'same command/session instance owns both attempts');
  assert.notEqual(world.bridge, firstBridge, 'product allocates a fresh attempt bridge');
  await waitFor(() => world.attempts.slice(frameStart).some((frame) => frame.phase === 'prompting'));
  world.bridge.answer(second);
  await waitFor(() => world.attempts.slice(frameStart).some((frame) => frame.phase === 'closed'));
  const browser = world.attempts.slice(frameStart).find((frame) => frame.phase === 'waiting_browser')!.browser as {
    message: string; code: string;
  };
  assert.equal(browser.message, `externally supplied ${first}; current ${MARKER}`, 'old plaintext is outside the new filter scope');
  assert.equal(browser.code, MARKER, 'new attempt still redacts its own answer');
  assertClean(JSON.stringify({ attempts: world.attempts.slice(frameStart), results: world.results.slice(resultStart),
    logs: world.logger.lines.slice(logStart) }), second, 'second attempt exits');
  assert.deepEqual(received, [{ key: FLOW_KEY, value: first }, { key: secondKey, value: second }], 'each flow receives only its own answer');
  assert.equal(world.attempts.slice(frameStart).filter((frame) => frame.phase === 'closed').length, 1);
  assert.ok(commandBridge.loginRevision > revisionBefore, 'session revision carries across fresh attempt bridges');
  assert.equal(redactionCount(world.bridge), 0);
  world.bridge.dispose();
});

test('作用域：dispose() 清空登记集合（未结算挂起态）', async () => {
  const world = makeWorld();
  const secret = 'sk-fixture-3';
  world.run = async (interaction) => {
    await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' });
    await new Promise<void>(() => {}); // 挂起：隔离 dispose 的清空（不经结算路径）
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.answer(secret);
  assert.ok(redactionCount(world.bridge) >= 1, '前置：answer 已登记');
  world.bridge.dispose();
  assert.equal(redactionCount(world.bridge), 0, 'dispose() 清空登记集合');
});

test('登记策略：select 的答案（option id）不登记——回传合同值，不得脱敏后续文案', async () => {
  const world = makeWorld();
  world.run = async (interaction) => {
    const chosen = await interaction.prompt({
      kind: 'select',
      message: 'Pick one',
      options: [{ id: 'browser-login', label: 'Browser' }],
    });
    interaction.notify({ message: `picked ${chosen}` });
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.answer('browser-login');
  await world.waitForWaitingBrowser();
  const browser = world.attempts.find((p) => p.phase === 'waiting_browser')!.browser as { message: string };
  assert.equal(browser.message, 'picked browser-login', 'id 原样出现在后续文案（未登记）');
});


/**
 * key 臂（reference 行）世界：settings 里 `llm-pi-ai.providers.zhipu.apiKeyEnv`
 * 可从外部改写（模拟 prompt 窗口内的改绑），credentials 带 describe/set 面。
 * 场景来自 合成复现：prompt 窗口里新绑定名恰为已答明文（或其后缀）时，
 * 「target changed during prompt」的 logger.warn 不得原样输出它。
 */
const REF_ROW_ID = loginRowId({ provider: 'zhipu', source: 'llm-pi-ai', refOrKey: 'zhipu' });

interface KeyArmWorld {
  setCurrentRef(ref: string): void;
  setCalls: Array<{ ref: string; value: string }>;
  events: Array<Record<string, unknown> & { phase?: string }>;
  results: Array<{ text: string; outcome?: string }>;
  logger: Logger & { lines: string[] };
  bridge: LoginBridge;
  waitForPrompting(): Promise<void>;
  waitForClosed(): Promise<void>;
  /** 全部出站面拼接（login_attempt 帧载荷 + command_result + logger）。 */
  surface(): string;
}

function makeKeyArmWorld(): KeyArmWorld {
  let currentRef = 'ZHIPU_API_KEY';
  const setCalls: Array<{ ref: string; value: string }> = [];
  const logger = recordingLogger();
  const events: Array<Record<string, unknown> & { phase?: string }> = [];
  const results: Array<{ text: string; outcome?: string }> = [];
  const bridge = new LoginBridge(
    {
      pushControl: (event) => events.push(event.payload as never),
      pushResult: (text, outcome) => results.push({ text, ...(outcome === undefined ? {} : { outcome }) }),
      resolveRow: (id) => loginRowFromRowId(id) ?? undefined,
      authorization: {
        list: () => [],
        begin: async () => {
          throw new Error('key arm must never reach authorization.begin');
        },
        cancel: () => {},
      },
      credentials: {
        describeRecord: async () => ({ configured: false }),
        describe: async () => ({ configured: false, source: 'file', writable: true }),
        set: async (ref: string, value: string) => {
          setCalls.push({ ref, value });
        },
      },
      settings: {
        describe: () => [{ ns: 'llm-pi-ai', value: { providers: { zhipu: { apiKeyEnv: currentRef } } } }],
      } as never,
      logger,
      onSettled: () => () => {},
      onRecordUpdated: () => () => {},
    },
    0,
  );
  return {
    setCurrentRef: (ref: string) => {
      currentRef = ref;
    },
    setCalls,
    events,
    results,
    logger,
    bridge,
    async waitForPrompting(): Promise<void> {
      await waitFor(() => events.some((p) => p.phase === 'prompting'));
    },
    async waitForClosed(): Promise<void> {
      await waitFor(() => events.some((p) => p.phase === 'closed'));
    },
    surface(): string {
      return JSON.stringify({ attempts: events, results, logs: logger.lines });
    },
  };
}

/** 共用断言：写入已丢弃 + 三出口干净 + 「目标已变」仍可读。 */
async function assertA1Clean(keyArm: KeyArmWorld, secret: string): Promise<void> {
  assert.equal(keyArm.bridge.begin(REF_ROW_ID), 'started');
  await keyArm.waitForPrompting();
  keyArm.setCurrentRef(secret); // prompt 窗口里外部改绑：新引用名恰为已答明文/后缀
  keyArm.bridge.answer(secret);
  await keyArm.waitForClosed();
  assert.deepEqual(keyArm.setCalls, [], '目标已变 → 写入已丢弃（零 set）');
  const settled = keyArm.events.find((frame) => frame.phase === 'closed')!.settled as {
    outcome: string;
    message: string;
    tone: string;
  };
  assert.equal(settled.outcome, 'failed');
  assert.equal(settled.tone, 'neutral');
  assert.equal(settled.message, t('login.ref.recheck_failed', { ref: 'ZHIPU_API_KEY' }), '结算仍点名原目标、如实呈现');
  assertClean(keyArm.surface(), secret, 'A1 surface');
  const warnLine = keyArm.logger.lines.find((line) => line.includes('target changed during prompt'));
  assert.ok(warnLine !== undefined, '日志仍陈述「目标已变、写入已丢弃」这一可确证事实');
  assert.ok(warnLine.includes(MARKER), '日志中的新绑定名已脱敏（不是省略日志）');
}

test('A1① 改绑后新绑定名=完整答案：logger/帧/结果三出口干净，事实仍可读', async () => {
  await assertA1Clean(makeKeyArmWorld(), 'sk_SYNTHETIC_L12_A1_9341');
});

test('A1② 新绑定名=答案的 8 字后缀：后缀同样不出现在任何出站面', async () => {
  const secret = 'sk-' + 'a'.repeat(20) + 'refvalue';
  const world = makeKeyArmWorld();
  assert.equal(world.bridge.begin(REF_ROW_ID), 'started');
  await world.waitForPrompting();
  world.setCurrentRef(secret.slice(-8)); // 同款：WER_9341 形态的后缀引用名
  world.bridge.answer(secret);
  await world.waitForClosed();
  assert.deepEqual(world.setCalls, [], '目标已变 → 写入已丢弃（零 set）');
  assertClean(world.surface(), secret, 'A1② surface');
  const warnLine = world.logger.lines.find((line) => line.includes('target changed during prompt'));
  assert.ok(warnLine !== undefined && warnLine.includes(MARKER), '日志过闸且保留事实');
});

test('启动凭据错误识别 cause，不打印凭据或尚未加载的交互操作', async () => {
  const { startupDiagnostic, diagnosticText } = await import('../src/runtime/model-diagnostics.js');
  const { isSensitivePreviewLine } = await import('../src/runtime/change-safety.js');
  const error = Object.assign(new Error('no API key for provider route "x"; export DEEPSEEK_API_KEY; token=fixture-private'), {
    code: 'MISSING_CREDENTIAL',
  });
  const line = startupDiagnostic(new Error('cannot start', { cause: error }), 'demo');
  assert.match(line, /demo.*DEEPSEEK_API_KEY/);
  const required = startupDiagnostic(new Error('startup failed: credentials (required) fixture-private'));
  assert.match(required, /凭据服务|credentials service/);
  assert.doesNotMatch(required, /fixture-private|\/login/u);
  assert.match(line, /凭据服务|credentials service/);
  assert.doesNotMatch(line, /fixture-private|\/login|\/model|dsh login|清空|删除/u);
  const sample = 'fixture-private';
  const url = new URL('https://example.invalid');
  url.username = 'name';
  url.password = sample;
  const cookie = `session=${sample}`;
  for (const message of [
    `Authorization: Bearer ${sample}`, `https://example.invalid/?key=${sample}`,
    url.href, JSON.stringify({ api_key: sample }),
    `sk-${sample}`, `Cookie: ${cookie}`, `--api-key ${sample}`,
    'sk_' + sample, 'AKIA' + 'X'.repeat(16), 'ASIA' + '0'.repeat(16),
    'eyJ' + ['fixture', 'payload', 'signature'].join('.'),
    'credential: <sample>', 'credentials: <sample>', 'signature: <sample>',
    'Authorization: Digest <sample>', 'Authorization: Token <sample>',
    'https://example.invalid/?token=<sample>',
  ]) {
    assert.match(diagnosticText(message), /已隐藏|Diagnostic hidden/);
    assert.ok(isSensitivePreviewLine(message));
  }
  assert.equal(isSensitivePreviewLine('ordinary revised line'), false);
  assert.equal(diagnosticText('\u001b[31mHTTP 429\u001b[0m'), 'HTTP 429');
});

test('diagnostics and previews reject ambiguous escapes, hidden separators and over-budget text as a whole', async () => {
  const { diagnosticText, diagnosticLimit } = await import('../src/runtime/model-diagnostics.js');
  const { previewAllowed, previewIssue } = await import('../src/runtime/change-safety.js');
  for (const path of ['nested/.env/private', '/.ssh/key', '/a/b/id_rsa', '/a/secret.pem']) {
    assert.equal(previewIssue({ path }), 'restricted');
  }
  for (const value of [
    'a'.repeat(30000), '?'.repeat(30000), 'eyJ'.repeat(15000), '-----BEGIN '.repeat(10000),
    'api\x1b[0m_key: secret123456', 'api\u200b_key: sk1234567890', 'ap\u2060i\x9b31m_key=fixture',
    'private\x1b]incomplete', 'b'.repeat(diagnosticLimit) + ' token=fixture',
    ['-----BEGIN', 'OPENSSH', 'PRIVATE KEY-----'].join(' '), 'x?foo?=value', 'x??=value',
  ]) {
    assert.match(diagnosticText(value), /已隐藏|Diagnostic hidden/);
    assert.equal(previewAllowed([{ lines: ['ok', value] }]), false);
  }
  for (const value of ['can retry later', 'HTTP 429', 'a'.repeat(diagnosticLimit), 'eyJ'.repeat(4000)]) {
    assert.equal(diagnosticText(value), value.length > 2048 ? value.slice(0, 2048) + '…' : value);
    assert.equal(previewAllowed([{ lines: [value] }]), true);
  }
  assert.equal(previewAllowed([{ lines: ['first'] }, { lines: Array(65536).fill('') }]), false);
});
