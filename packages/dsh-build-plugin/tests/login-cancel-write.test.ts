/**
 * 取消与迟到写入（12b2 的 TS 切片）：
 *
 * flow 忽略 signal 的场景下 `cancel` → `settled` 之后记录仍会出现 ——
 * 界面**不得**出现「已取消，未写入」这类措辞，而是「已取消，但该凭据仍被
 * 写入了；可用 /logout 删除」，且**不触发自动启用**（自动启用是 的事，
 * 本切片的结构边界：桥的依赖面里没有 settings 写入通道，settings 记账
 * 保持空）。
 *
 * 对照腿：取消且无记录出现 → 中性「已取消」——两条腿都不得声称「未写入」。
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
  run: ((interaction: LoginInteraction, key: string) => Promise<void>) | null;
  pushed: Array<Record<string, unknown> & { phase?: string }>;
  results: Array<{ text: string; outcome?: string }>;
  logger: Logger & { lines: string[] };
  /** settings 写入记账（桥依赖面没有该通道；必须保持空 —— 不触发自动启用）。 */
  settingsWrites: string[];
  bridge: LoginBridge;
  auth: LoginBeginAuthorizationSeam & { beginCalls: LoginBeginRequest[]; cancelCalls: string[]; inFlight: Set<string> };
  /** 宿主同款 record 写入：落账 + 触发 `credentials/record-updated`（顺序同宿主：先写后发）。 */
  writeRecord(key: string): void;
  selectRow(): Promise<void>;
  waitForPrompting(): Promise<void>;
  waitForClosed(): Promise<void>;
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
  const settingsWrites: string[] = [];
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
    3,
  );

  const world: World = {
    run: null,
    pushed: events,
    results,
    logger,
    settingsWrites,
    bridge,
    auth,
    writeRecord(key: string): void {
      // 宿主同款：真实写先落（credentials 假体可见），record-updated 后发。
      records.set(key, true);
      fire('credentials/record-updated', key);
    },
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
      return JSON.stringify({ events, results, logs: logger.lines, settingsWrites, bridgeState: bridge });
    },
  };
  worldRef.world = world;
  return world;
}

test('取消后仍写入：flow 忽略 decline，写入落在 settled 之前、结算重读看见 → 文案是「已取消，但该凭据仍被写入了；可用 /logout 删除」，绝不出现「已取消，未写入」', async () => {
  const world = makeWorld();
  world.run = async (interaction, key) => {
    try {
      await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' });
    } catch {
      // 取消不阻止写入（abort 探针实测：mutation 与 settle 脱钩）
      // —— flow 忽略拒答，把记录写下去，然后仍以 decline 收场（宿主折成
      // cancelled）。写入发生在 settled 之前，结算时的重读必须看见它。
      world.writeRecord(key);
      throw new AuthorizationDeclinedError();
    }
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.cancel();
  await world.waitForClosed();
  await sleep(20);
  const settled = world.pushed.find((p) => p.phase === 'closed')!.settled as {
    outcome: string;
    message: string;
    tone: string;
  };
  assert.equal(settled.outcome, 'cancelled');
  assert.equal(settled.tone, 'neutral', '取消文案中性（无错误色）');
  assert.equal(settled.message, t('login.cancelled.written'), '结算帧如实告知写入事实');
  assert.equal(world.results.at(-1)!.text, t('login.cancelled.written'), 'command_result 同款文案');
  const surface = world.leakSurface();
  assert.ok(!surface.includes('未写入'), '绝不出现「已取消，未写入」类措辞');
  assert.ok(!surface.includes('not written'), 'en 列同款禁令');
  // 不触发自动启用：settings 写入记账为空（桥的依赖面没有 settings 通道）。
  assert.deepEqual(world.settingsWrites, []);
});

test('对照腿：取消且无记录出现 → 中性「已取消」；同样不声称「未写入」', async () => {
  const world = makeWorld();
  world.run = async (interaction) => {
    await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' }); // decline 直接传播
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.cancel();
  await world.waitForClosed();
  await sleep(20);
  const settled = world.pushed.find((p) => p.phase === 'closed')!.settled as { outcome: string; message: string; tone: string };
  assert.equal(settled.outcome, 'cancelled');
  assert.equal(settled.tone, 'neutral');
  assert.equal(settled.message, t('login.cancelled.plain'));
  assert.ok(!world.leakSurface().includes('未写入'), '两条腿都不得声称「未写入」');
});

test('写入落在结算重读之后：record-updated（settle 后）呈现「在本次尝试之后又发生了变化」，同样不出现「未写入」', async () => {
  const world = makeWorld();
  world.run = async (interaction) => {
    await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' });
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.cancel();
  await world.waitForClosed();
  assert.equal(
    (world.pushed.find((p) => p.phase === 'closed')!.settled as { message: string }).message,
    t('login.cancelled.plain'),
    '前置：结算时记录尚未出现',
  );
  // 迟到写入（脱钩 mutation 在结算重读后才落地）：record-updated 只带 key，
  // 呈现按可确证事实收窄 —— 不声称「已取消，未写入」。
  world.writeRecord(FLOW_KEY);
  await waitFor(() => world.results.some((r) => r.text === t('login.record.changed_after')));
  assert.ok(!world.leakSurface().includes('未写入'));
});
