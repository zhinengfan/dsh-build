/**
 * DeepSeek key 备选臂（12 的 TS 切片）：
 *
 * - key 臂只 `credentials.set(ref, value)`：不写 pi-ai record、不写 profile、
 *   不落归属标记；`set` 的目标恰是该行解析出的引用名；`SETTINGS_CONFLICT`
 *   与本路径无关（零 settings 写入）；
 * - 文案点明引用名（prompting 帧与结算文案都带 {ref}）；secret 单通道不变量
 *   延续（明文与后缀不进任何帧/结果/日志）；
 * - 引用来自启动环境（`describe().source === 'env'`）时 `set` 被拒——不发题、
 *   如实回报，绝不报成功；`writable === false` 同理；set 抛错如实报错；
 *   取消（Esc）中性「已取消」且零写入；
 * 账号臂在本片仍走 的 seam begin 形态（不写任何东西由宿主 grant 承
 *   担）——本文件以「key 臂全程零 seam begin/零 record 调用」反证臂不串。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Logger } from '@deepseek-ai/cordis';

import { setUiLocale, t } from '../src/i18n.js';
import { LoginBridge } from '../src/login-bridge.js';
import type { LoginBeginAuthorizationSeam } from '../src/login-bridge.js';
import type { LoginRow, LoginSettingsSeam } from '../src/login.js';
import type { PresentationEvent } from '../src/types.js';

setUiLocale('zh');

function recordingLogger(): Logger & { lines: string[] } {
  const lines: string[] = [];
  const push = (message: string) => lines.push(message);
  return { lines, info: push, warn: push, error: push, debug: push } as never;
}

async function waitFor(condition: () => boolean, ms = 1000): Promise<void> {
  const start = Date.now();
  while (!condition()) {
    if (Date.now() - start > ms) throw new Error('waitFor: condition not met in time');
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}

const sleep = (ms: number): Promise<void> => new Promise((resolve) => setTimeout(resolve, ms));


const OFFICIAL_ROW: LoginRow = {
  identity: { provider: 'deepseek', source: 'llm-deepseek', refOrKey: 'official' },
  kind: 'reference',
  label: 'DeepSeek',
};
const PIAI_REF_ROW: LoginRow = {
  identity: { provider: 'acme', source: 'llm-pi-ai', refOrKey: 'acme' },
  kind: 'reference',
  label: 'acme',
};

interface RefInfo {
  configured: boolean;
  source?: string;
  writable?: boolean;
}

interface RefHarness {
  bridge: LoginBridge;
  logger: Logger & { lines: string[] };
  frames: Array<Record<string, unknown> & { phase?: string }>;
  results: Array<{ text: string; outcome?: string }>;
  setCalls: Array<{ ref: string; value: string }>;
  /** record 面（record/profile 写入的反证收集器）。 */
  modifyRecordCalls: string[];
  deleteRecordCalls: string[];
  /** settings 写入面（profile/标记的反证收集器）。 */
  settingsWrites: Array<{ ns: string; patch?: unknown; ops?: unknown }>;
}

function makeRefHarness(options: {
  /** 引用名 → describe 返回（缺省 configured:false + file/可写）。 */
  refs?: Record<string, RefInfo>;
  /** 引用名 → 现读到的引用名（settings describe 的 value 段）。 */
  resolvedRefs?: Record<string, string>;
  /** `set` 的行为（缺省成功）。 */
  setBehavior?: 'ok' | 'throw' | 'succeed-but-unconfirmed';
}): RefHarness {
  const logger = recordingLogger();
  const frames: Array<Record<string, unknown> & { phase?: string }> = [];
  const results: Array<{ text: string; outcome?: string }> = [];
  const setCalls: Array<{ ref: string; value: string }> = [];
  const modifyRecordCalls: string[] = [];
  const deleteRecordCalls: string[] = [];
  const settingsWrites: Array<{ ns: string; patch?: unknown; ops?: unknown }> = [];
  // 引用状态表：set 成功会翻 configured（succeed-but-unconfirmed 例外——
  // set 落笔但重读仍 configured:false，模拟「事后读不回」的宿主形态）。
  const refState = new Map<string, RefInfo>(
    Object.entries(options.refs ?? {}).map(([ref, info]) => [ref, { ...info }]),
  );
  const settings = {
    describe: () => [
      {
        ns: 'llm-deepseek',
        value: { apiKeyEnv: options.resolvedRefs?.official ?? 'DEEPSEEK_API_KEY' },
      },
      {
        ns: 'llm-pi-ai',
        value: { providers: options.resolvedRefs?.acme !== undefined ? { acme: { apiKeyEnv: options.resolvedRefs.acme } } : {} },
      },
    ],
    // record/profile/标记写入的 tripwire：key 臂必须零调用。
    update: async (ns: string, patch: object) => {
      settingsWrites.push({ ns, patch });
    },
    mutate: async (ns: string, ops: readonly unknown[]) => {
      settingsWrites.push({ ns, ops });
    },
  } as unknown as LoginSettingsSeam;
  const bridge = new LoginBridge(
    {
      pushControl: (event: PresentationEvent) => frames.push(event.payload as never),
      pushResult: (text, outcome) => results.push({ text, ...(outcome === undefined ? {} : { outcome }) }),
      resolveRow: () => undefined,
      authorization: {
        list: () => [],
        begin: async () => {
          throw new Error('key arm must never reach authorization.begin');
        },
        cancel: () => {},
      } as LoginBeginAuthorizationSeam,
      credentials: {
        describeRecord: async () => ({ configured: false }),
        describe: async (ref: string) => refState.get(ref) ?? { configured: false, source: 'file', writable: true },
        set: async (ref: string, value: string) => {
          setCalls.push({ ref, value });
          if (options.setBehavior === 'throw') throw new Error('credential store is read-only');
          if (options.setBehavior !== 'succeed-but-unconfirmed') {
            refState.set(ref, { configured: true, source: 'file', writable: true });
          }
        },
        // record 面假体：任何 record 写入都被记账（key 臂必须零调用）。
        modifyRecord: async (key: string) => {
          modifyRecordCalls.push(key);
          return {} as never;
        },
        deleteRecord: async (key: string) => {
          deleteRecordCalls.push(key);
        },
      } as never,
      settings,
      logger,
      onSettled: () => () => {},
      onRecordUpdated: () => () => {},
    },
    0,
  );
  return { bridge, logger, frames, results, setCalls, modifyRecordCalls, deleteRecordCalls, settingsWrites };
}

interface FrameView {
  phase?: string;
  prompt?: { kind?: string; message?: string };
  settled?: { outcome: string; message: string; tone: string };
}
const promptingOf = (h: RefHarness): FrameView =>
  (h.frames.find((frame) => frame.phase === 'prompting') ?? {}) as FrameView;
const settledOf = (h: RefHarness): { outcome: string; message: string; tone: string } =>
  (h.frames.find((frame) => frame.phase === 'closed') as FrameView).settled!;


test('key 臂（官方行）：只 set 该引用，零 record/profile/标记写入，文案点明引用名', async () => {
  const h = makeRefHarness({ refs: { DEEPSEEK_API_KEY: { configured: false, source: 'file', writable: true } } });
  assert.equal(h.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'prompting'));
  const prompt = promptingOf(h).prompt!;
  assert.equal(prompt.kind, 'secret', 'secret 单通道');
  assert.ok(prompt.message!.includes('DEEPSEEK_API_KEY'), 'prompt 文案点明引用名');
  const value = 'sk-fixture-0';
  h.bridge.answer(value);
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  // 唯一写入 = set 该引用。
  assert.deepEqual(h.setCalls, [{ ref: 'DEEPSEEK_API_KEY', value }], 'set 的目标恰是该引用');
  assert.deepEqual(h.modifyRecordCalls, [], '零 record 写入');
  assert.deepEqual(h.deleteRecordCalls, [], '零 record 删除');
  assert.deepEqual(h.settingsWrites, [], '零 settings 写入（无 profile、无归属标记；SETTINGS_CONFLICT 与本路径无关）');
  // 结算：成功只说引用已写入（不说「你已登录」）。
  const settled = settledOf(h);
  assert.equal(settled.outcome, 'authorized');
  assert.equal(settled.tone, 'success');
  assert.equal(settled.message, t('login.ref.written', { ref: 'DEEPSEEK_API_KEY' }));
  assert.equal(h.results.at(-1)!.outcome, 'success');
  // secret 单通道：明文与其后缀不进任何帧/结果/日志。
  const allOut = JSON.stringify(h.frames) + '\n' + JSON.stringify(h.results) + '\n' + h.logger.lines.join('\n');
  assert.ok(!allOut.includes(value), '明文不出现在任何呈现面');
  assert.ok(!allOut.includes(value.slice(-6)), '后缀片段同样不出现');
});

test('key 臂（pi-ai 引用行）：同样只写引用，全程零 seam begin（不跑 flow）', async () => {
  const h = makeRefHarness({ resolvedRefs: { acme: 'ACME_KEY_REF' } });
  assert.equal(h.bridge.begin(PIAI_REF_ROW), 'started');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'prompting'));
  assert.ok(promptingOf(h).prompt!.message!.includes('ACME_KEY_REF'), '文案点明该行的引用名');
  h.bridge.answer('acme-key-value-42');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  assert.deepEqual(h.setCalls, [{ ref: 'ACME_KEY_REF', value: 'acme-key-value-42' }]);
  assert.equal(settledOf(h).outcome, 'authorized');
  // 反证：arm 不串——本假体的 begin 一调用就抛错，能走到结算即证明零 begin。
});


test('引用来自启动环境（source=env）：不发题、不调用 set、中性如实回报', async () => {
  const h = makeRefHarness({ refs: { DEEPSEEK_API_KEY: { configured: true, source: 'env', writable: true } } });
  assert.equal(h.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  await sleep(20);
  assert.deepEqual(h.setCalls, [], 'env 来源的 set 被拒（预检后不发动）');
  assert.equal(h.frames.some((frame) => frame.phase === 'prompting'), false, '不把用户拖进注定失败的输入');
  const settled = settledOf(h);
  assert.equal(settled.message, t('login.ref.env', { ref: 'DEEPSEEK_API_KEY' }), '文案如实回报来源');
  assert.equal(settled.tone, 'neutral', '不谎称成功（中性，无错误色）');
  assert.ok(!settled.message.includes('已写入'), '不得声称写入');
});

test('describe().writable === false：同理不发题、不写入、中性回报', async () => {
  const h = makeRefHarness({ refs: { DEEPSEEK_API_KEY: { configured: true, source: 'file', writable: false } } });
  assert.equal(h.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  assert.deepEqual(h.setCalls, []);
  assert.equal(settledOf(h).message, t('login.ref.not_writable', { ref: 'DEEPSEEK_API_KEY' }));
  assert.equal(settledOf(h).tone, 'neutral');
});

test('set 抛错（非 env 遮蔽的宿主拒绝）：如实报错（error 色），不报成功', async () => {
  const h = makeRefHarness({
    refs: { DEEPSEEK_API_KEY: { configured: false, source: 'file', writable: true } },
    setBehavior: 'throw',
  });
  assert.equal(h.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'prompting'));
  h.bridge.answer('sk-fixture-2');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  const settled = settledOf(h);
  assert.equal(settled.outcome, 'failed');
  assert.equal(settled.tone, 'error');
  assert.equal(settled.message, t('login.ref.set_failed', { ref: 'DEEPSEEK_API_KEY', message: 'credential store is read-only' }));
  assert.ok(!JSON.stringify(h.results).includes('已写入'), '不报成功');
});

test('set 成功但重读确认不了：中性「未能确认」，不谎称写入成功', async () => {
  const h = makeRefHarness({
    // set 落笔但状态不翻转（succeed-but-unconfirmed）→ 重读仍 configured:false。
    refs: { DEEPSEEK_API_KEY: { configured: false, source: 'file', writable: true } },
    setBehavior: 'succeed-but-unconfirmed',
  });
  assert.equal(h.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'prompting'));
  h.bridge.answer('sk-fixture-1');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  const settled = settledOf(h);
  assert.equal(settled.message, t('login.ref.unconfirmed', { ref: 'DEEPSEEK_API_KEY' }));
  assert.equal(settled.tone, 'neutral');
  assert.equal(settled.outcome, 'failed');
});


test('Esc 取消（prompting）：中性「已取消」，零写入', async () => {
  const h = makeRefHarness({});
  assert.equal(h.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'prompting'));
  h.bridge.cancel();
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  assert.deepEqual(h.setCalls, [], '取消必然未写入（set 只在答案之后）');
  const settled = settledOf(h);
  assert.equal(settled.outcome, 'cancelled');
  assert.equal(settled.message, t('login.cancelled.plain'), '中性，无错误色/错误词');
  assert.equal(h.results.at(-1)!.outcome, undefined);
});

test('引用名解析不出（ns 缺失/schema 无叶）：不猜名、不落笔，中性结算', async () => {
  const h = makeRefHarness({});
  // 把官方行的引用名来源抽掉：settings 无 llm-deepseek ns。
  const bridge = new LoginBridge(
    {
      pushControl: (event: PresentationEvent) => h.frames.push(event.payload as never),
      pushResult: (text, outcome) => h.results.push({ text, ...(outcome === undefined ? {} : { outcome }) }),
      resolveRow: () => undefined,
      credentials: {
        describeRecord: async () => ({ configured: false }),
        describe: async () => ({ configured: false, source: 'file', writable: true }),
        set: async (ref: string, value: string) => {
          h.setCalls.push({ ref, value });
        },
      } as never,
      settings: { describe: () => [{ ns: 'llm-pi-ai', value: { providers: {} } }] } as LoginSettingsSeam,
      logger: h.logger,
      onSettled: () => () => {},
      onRecordUpdated: () => () => {},
    },
    0,
  );
  assert.equal(bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  assert.deepEqual(h.setCalls, []);
  assert.equal(h.frames.some((frame) => frame.phase === 'prompting'), false, '无引用名不发题');
  assert.equal(settledOf(h).message, t('login.ref.unresolved'));
  assert.equal(settledOf(h).tone, 'neutral');
});


test('过期 revision 的 answer 不进 key 臂（actions 层门在桥外，这里钉桥的幂等）', async () => {
  const h = makeRefHarness({});
  assert.equal(h.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'prompting'));
  h.bridge.answer('first-value-1'); // 恰好消费一次
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  const before = h.frames.length;
  h.bridge.answer('late-value-2'); // 结算后迟到 answer：无 pending → no-op
  await sleep(20);
  assert.equal(h.frames.length, before, '结算后零新帧');
  assert.deepEqual(h.setCalls.length, 1, '明文只消费一次');
});
