/**
 * 迟到写入不归因（12c 的 TS 切片）：
 *
 * `credentials/record-updated` 只带 key、不带尝试身份 —— 结算之后同 key 又
 * 变化：文案**只说**「该凭据在本次尝试之后又发生了变化」，不出现「你的登录
 * 已完成」这类归因措辞；record 被删除 → 「该凭据已被删除」。外部编辑与已
 * 取消 flow 的迟到写入是**同一个事件**，呈现必须一致（不假装能区分）。
 *
 * 另一条腿钉成功文案的措辞纪律：authorized 结算只说「该凭据已写入」，绝不
 * 说「你已登录」；其后同 key 再变化仍只说「又发生了变化」。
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
  bridge: LoginBridge;
  auth: LoginBeginAuthorizationSeam & { beginCalls: LoginBeginRequest[]; cancelCalls: string[]; inFlight: Set<string> };
  /** 宿主同款 record 写入：落账 + 触发 `credentials/record-updated`（顺序同宿主）。 */
  writeRecord(key: string): void;
  /** 宿主同款 record 删除：删账 + 触发事件。 */
  eraseRecord(key: string): void;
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
    7,
  );

  const world: World = {
    run: null,
    pushed: events,
    results,
    logger,
    bridge,
    auth,
    writeRecord(key: string): void {
      records.set(key, true);
      fire('credentials/record-updated', key);
    },
    eraseRecord(key: string): void {
      records.delete(key);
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
      return JSON.stringify({ events, results, logs: logger.lines, bridgeState: bridge });
    },
  };
  worldRef.world = world;
  return world;
}

test('settled 后同 key 又变化：文案只说「该凭据在本次尝试之后又发生了变化」，不出现「你的登录已完成」', async () => {
  const world = makeWorld();
  world.run = async (interaction) => {
    await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' }); // decline → cancelled
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.cancel();
  await world.waitForClosed();
  assert.equal(
    (world.pushed.find((p) => p.phase === 'closed')!.settled as { message: string }).message,
    t('login.cancelled.plain'),
    '前置：结算时记录尚未出现 → 中性「已取消」',
  );
  // 外部编辑 / 已取消 flow 的迟到写入 —— 同一个事件、同一个 key，无法也不
  // 需要区分：呈现同一行不归因文案。
  world.writeRecord(FLOW_KEY);
  await waitFor(() => world.results.some((r) => r.text === t('login.record.changed_after')));
  assert.equal(world.results.at(-1)!.outcome, undefined, '中性行（无 ✓/✗ 前缀）');
  const surface = world.leakSurface();
  assert.ok(!surface.includes('登录已完成'), '不写「你的登录已完成」');
  assert.ok(!surface.includes('logged in'), 'en 列同款禁令');
});

test('record 被删除 → 「该凭据已被删除」；外部编辑与迟到写入两种成因呈现一致', async () => {
  const world = makeWorld();
  world.run = async (interaction) => {
    await interaction.prompt({ kind: 'secret', message: 'Enter zhipu API key' });
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.cancel();
  await world.waitForClosed();
  // 成因一（外部编辑）：写入 → 「又发生了变化」。
  world.writeRecord(FLOW_KEY);
  await waitFor(() => world.results.some((r) => r.text === t('login.record.changed_after')));
  const externalEditLine = world.results.at(-1)!.text;
  // 删除 → 「已被删除」。
  world.eraseRecord(FLOW_KEY);
  await waitFor(() => world.results.some((r) => r.text === t('login.record.deleted')));
  assert.equal(world.results.at(-1)!.text, t('login.record.deleted'));
  // 成因二（已取消 flow 的迟到写入，同一事件）：再次写入 → 与成因一逐字一致。
  world.writeRecord(FLOW_KEY);
  await waitFor(() => world.results.filter((r) => r.text === t('login.record.changed_after')).length === 2);
  const lateWriteLine = world.results.at(-1)!.text;
  assert.equal(externalEditLine, lateWriteLine, '两种成因呈现一致（不假装能区分）');
});

test('authorized 结算只说「该凭据已写入」（不说「你已登录」）；其后同 key 再变化仍只说「又发生了变化」', async () => {
  const world = makeWorld();
  world.run = async (interaction) => {
    await interaction.prompt({ kind: 'text', message: 'Paste the redirect URL' });
    // flow 正常收场（宿主视角：记录已提交）→ authorized。
  };
  await world.selectRow();
  await world.waitForPrompting();
  world.bridge.answer('http://localhost:53692/callback');
  await world.waitForClosed();
  const settled = world.pushed.find((p) => p.phase === 'closed')!.settled as { outcome: string; message: string; tone: string };
  assert.equal(settled.outcome, 'authorized');
  assert.equal(settled.message, t('login.settled.authorized'));
  assert.equal(settled.tone, 'success');
  const surface = world.leakSurface();
  assert.ok(!surface.includes('你已登录'), '成功文案不说「你已登录」');
  assert.ok(!surface.includes('logged in'), 'en 列同款禁令');
  // 其后同 key 又变化（例如用户重新登录覆盖）：仍是「又发生了变化」。
  world.writeRecord(FLOW_KEY);
  await waitFor(() => world.results.some((r) => r.text === t('login.record.changed_after')));
});
