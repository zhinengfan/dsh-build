/**
 * secret 通道（5 的 TS 切片）：
 *
 * - 明文**只**经 `login-answer`（测试即 Rust，动作由本文件构造）一次上行；
 *   桥拿到后立即 resolve 进 flow 的 prompt resolver 并清引用 —— 控制事件
 *   快照、`command_result`、日志、错误文案、假 Session Log 里都不出现该值
 *   （含后缀片段）；提交后桥不保留明文。
 * - `text` prompt：同款全量缺席断言；`select` prompt：选中 option.id 在
 *   事件里的唯一合法出现位是 prompting 帧的 options 列表（合同 §1 快照本
 *   就携带选项表），日志/结果/桥实例零出现。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Logger } from '@deepseek-ai/cordis';
import { AuthorizationDeclinedError } from '@deepseek-ai/dsh-authorization';

import { setUiLocale, t } from '../src/i18n.js';
import { loginRowId, loginRowFromRowId } from '../src/login.js';
import { LoginBridge } from '../src/login-bridge.js';
import type { LoginBeginAuthorizationSeam, LoginBeginRequest, LoginInteraction } from '../src/login-bridge.js';

setUiLocale('zh');

const FLOW_KEY = 'llm-pi-ai/zhipu';
const ROW_ID = loginRowId({ provider: 'zhipu', source: 'llm-pi-ai', refOrKey: 'zhipu', method: 'oauth' });

type Listener = (...args: unknown[]) => void;

interface World {
  /** 测试注入：flow 体（拿到 interaction 与 key）。 */
  run: ((interaction: LoginInteraction, key: string) => Promise<void>) | null;
  /** 假 Session Log 捕获：桥的依赖面里没有任何会话写入通道，它必须保持空。 */
  sessionAppends: string[];
  pushed: Array<Record<string, unknown> & { phase?: string }>;
  results: Array<{ text: string; outcome?: string }>;
  logger: Logger & { lines: string[] };
  bridge: LoginBridge;
  auth: LoginBeginAuthorizationSeam & { beginCalls: LoginBeginRequest[]; cancelCalls: string[]; inFlight: Set<string> };
  selectRow(): Promise<void>;
  waitForPrompting(): Promise<void>;
  waitForClosed(): Promise<void>;
  /** 全域可泄漏面拼接（帧载荷 + 结果 + 日志 + 假 Session Log + 桥实例）。 */
  leakSurface(): string;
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

function makeWorld(): World {
  const listeners = new Map<string, Listener[]>();
  const fire = (event: string, ...args: unknown[]): void => {
    for (const listener of listeners.get(event) ?? []) listener(...args);
  };
  const records = new Map<string, boolean>();
  const logger = recordingLogger();
  const sessionAppends: string[] = [];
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
          // decline 由宿主折成 cancelled（人说不要不是故障）。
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
      return [{ key: FLOW_KEY, label: 'zhipu', methods: [{ id: 'oauth', label: 'Browser sign-in' }] }].map((entry) => ({
        ...entry,
        inFlight: auth.inFlight.has(entry.key),
      }));
    },
  };

  const bridge = new LoginBridge(
    {
      pushControl: (event) => events.push(event.payload as never),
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
    5,
  );

  const world: World = {
    run: null,
    sessionAppends,
    pushed: events,
    results,
    logger,
    bridge,
    auth,
    async selectRow(): Promise<void> {
      assert.equal(bridge.begin(ROW_ID), 'started');
      await waitFor(() => auth.beginCalls.length >= 1);
    },
    async waitForPrompting(): Promise<void> {
      await waitFor(() => events.some((p) => p.phase === 'prompting'));
    },
    async waitForClosed(): Promise<void> {
      await waitFor(() => events.some((p) => p.phase === 'closed'));
    },
    leakSurface(): string {
      return JSON.stringify({
        events,
        results,
        logs: logger.lines,
        sessionLog: sessionAppends,
        bridgeState: bridge,
      });
    },
  };
  worldRef.world = world;
  return world;
}

// 唯一允许携带明文的动作（合同 §2.2）；测试即 Rust —— 提交就是调 bridge.answer。
const ANSWER_ACTION = 'login-answer';


test('secret：明文只在 login-answer 一次；帧/结果/日志/错误文案/假 Session Log 全部零出现', async () => {
  const world = makeWorld();
  const secret = 'sk-fixture-0';
  let delivered: string | null = null;
  world.run = async (interaction) => {
    delivered = await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' });
    // 明文已交付；flow 随后失败 —— 错误文案是最后一个可能被明文沾染的面。
    throw new Error('probe: flow failure after answer');
  };
  await world.selectRow();
  await world.waitForPrompting();
  const prompting = world.pushed.find((p) => p.phase === 'prompting')!;
  assert.equal((prompting.prompt as { kind: string }).kind, 'secret', '前置：secret prompt 帧');
  assert.equal(ANSWER_ACTION, 'login-answer');
  world.bridge.answer(secret);
  await world.waitForClosed();
  await sleep(20);
  assert.equal(delivered, secret, '值恰好送达 flow 的 prompt resolver 一次');
  assert.equal((world.pushed.find((p) => p.phase === 'closed')!.settled as { outcome: string }).outcome, 'failed');
  assert.ok(
    world.results.some((r) => r.text === t('login.settled.failed', { message: 'probe: flow failure after answer' })),
    '前置：错误文案已呈现',
  );
  const surface = world.leakSurface();
  assert.ok(!surface.includes(secret), '明文不出现在帧/结果/日志/假 Session Log/桥实例的任何一处');
  assert.ok(!surface.includes(secret.slice(-6)), '明文后缀片段同样零出现');
  assert.deepEqual(world.sessionAppends, [], '桥依赖面无会话写入通道：假 Session Log 保持空');
});

test('secret：submit 后桥内部不再持有明文（pendingPrompt 清空，用后即弃；重复 answer 是 no-op）', async () => {
  const world = makeWorld();
  const secret = 'DEEPSEEK_API_KEY_LIKE_VALUE_4567';
  world.run = async (interaction) => {
    await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' });
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.answer(secret);
  await world.waitForClosed();
  assert.equal(JSON.stringify(world.bridge).includes(secret), false, '桥实例序列化不含明文');
  // 提交后再次 answer：无待答 prompt，值无处落地（幂等 no-op）。
  world.bridge.answer(secret);
  await sleep(10);
  assert.ok(!world.leakSurface().includes(secret));
});


test('text：答案值同款断言 —— 帧载荷/结果/日志/桥实例零出现（含尾段片段）', async () => {
  const world = makeWorld();
  const answer = 'http://localhost:53692/callback?code=xyz-secretish-tail';
  let delivered: string | null = null;
  world.run = async (interaction) => {
    delivered = await interaction.prompt({
      kind: 'text',
      message: 'Complete login in your browser, or paste the redirect URL here:',
      placeholder: 'http://localhost:53692/callback',
    });
  };
  await world.selectRow();
  await world.waitForPrompting();
  const prompting = world.pushed.find((p) => p.phase === 'prompting')!;
  const section = prompting.prompt as { kind: string; message: string; placeholder?: string };
  assert.equal(section.kind, 'text');
  assert.equal(section.placeholder, 'http://localhost:53692/callback', 'placeholder 照快照（合同 §1）');
  world.bridge.answer(answer);
  await world.waitForClosed();
  await sleep(20);
  assert.equal(delivered, answer);
  // 答案值本身（含尾段）不在任何呈现面。
  const surface = world.leakSurface();
  assert.ok(!surface.includes(answer), 'text 答案零出现');
  assert.ok(!surface.includes('xyz-secretish-tail'), 'text 答案的尾段片段零出现');
});


test('select：选中 option.id 回传；它在事件里的唯一出现位是 prompting 帧的 options 列表', async () => {
  const world = makeWorld();
  const chosenId = 'paste-redirect-7777';
  let delivered: string | null = null;
  world.run = async (interaction) => {
    delivered = await interaction.prompt({
      kind: 'select',
      message: 'How do you want to continue?',
      options: [
        { id: 'browser', label: 'Open the browser' },
        { id: chosenId, label: 'Paste the redirect URL' },
      ],
    });
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.answer(chosenId); // Rust 回 option.id，不是 label（合同 §4）
  await world.waitForClosed();
  await sleep(20);
  assert.equal(delivered, chosenId, '选中的是 option.id');
  // 该 id 在全部事件载荷中的出现位：恰一次 —— prompting 帧的 options 列表。
  const idOccurrences = world.pushed.filter((p) => JSON.stringify(p).includes(chosenId));
  assert.equal(idOccurrences.length, 1, 'options 列表是唯一合法出现位');
  assert.equal((idOccurrences[0]!.prompt as { kind: string }).kind, 'select');
  // 结果/日志/桥实例零出现。
  const resultsAndLogs = JSON.stringify({ results: world.results, logs: world.logger.lines });
  assert.ok(!resultsAndLogs.includes(chosenId));
  assert.ok(!JSON.stringify(world.bridge).includes(chosenId), '桥不保留所选 id');
});
