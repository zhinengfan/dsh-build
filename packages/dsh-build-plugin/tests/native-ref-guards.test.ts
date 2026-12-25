/**
 * （反例 –）TS 修复切片：
 *
 * - **「恰好一个 credential-ref」是独立启动核对**：双叶 schema（一只带
 *   default）即使 `value.apiKeyEnv` 有生效值——包括真实 Schemastery 的
 *   default 展开（`twoLeavesWithSchemaExpandedValue`，官方 value 会自动填
 *   成 default）——行也停用 + 诊断点名实测叶子数（修复前生效值提前返回绕过
 *   计数，行带零诊断照常启用）。schema 不可得（describe 不携带）的降级
 *   合同：按**已取证的单叶合同放行**（生效值在场 = 宿主路由实际读取的绑定，
 *   「不可观测」≠「可证歧义」；登记时点已核对真实宿主 schema 为单叶），
 *   生效值也不在 → 照旧停用；
 * - **资格复验放在 seam begin 之前**：baseline 现读窗口
 *   （flowBindingChangedDuringBaseline）与在飞交接等待窗口
 *   （flowBindingChangedDuringQuiesce）里改绑 → 不 begin、不写 record、
 *   可见「列表已过期」说明（修复前两个等待窗口都不复查，flow 照跑并写出
 *   孤儿 record）；窗口内未改绑 → flow 照跑（复验不误伤）；
 * - **key 臂在 answer 之后、set 之前重核写入目标**：prompt 期间改绑
 *   （keyReboundDuringPrompt）/ 绑定消失（keyRefRemovedDuringPrompt）/
 *   schema 变歧义（keySchemaBecameAmbiguousDuringPrompt）→ 零 set、如实
 *   呈现、不报「已写入」（修复前答案写进旧目标并谎报成功）；对照
 *   keyUnresolvedBeforePrompt 仍 prompt0/set0；未变化 → 照常写入并点名
 *   当前 ref（复验不误伤）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Logger } from '@deepseek-ai/cordis';

import { setUiLocale, t } from '../src/i18n.js';
import { schemaCredentialRefDefault } from '../src/login.js';
import type { LoginRow, LoginSettingsDescriptor, LoginSettingsSeam } from '../src/login.js';
import { LoginBridge } from '../src/login-bridge.js';
import { buildNativeLoginRows, checkNativeEntries, nativeDisabledNotices } from '../src/login-native.js';
import type { NativeCheckSurface } from '../src/login-native.js';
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

/** credential-ref 叶子（default 可缺席）。 */
function refLeaf(def?: string): unknown {
  return {
    type: 'string',
    meta: { role: 'credential-ref', ...(def === undefined ? {} : { default: def }) },
  };
}

/** 双叶：一只带 default、一只不带（schema 演进里合法的形状）。 */
const TWO_LEAVES_ONE_DEFAULT = {
  apiKeyEnv: refLeaf('DEFAULT_REF'),
  alternate: refLeaf(),
};

function settingsOf(descriptors: LoginSettingsDescriptor[]): LoginSettingsSeam {
  return { describe: () => descriptors } as LoginSettingsSeam;
}

const FULL_SURFACE: NativeCheckSurface = {
  llm: { listProviders: () => [{ id: 'deepseek-official' }, { id: 'deepseek-account' }] },
  authorization: { list: () => [{ key: 'llm-pi-ai/deepseek' }, { key: 'deepseek-account-platform/default' }] },
  settings: settingsOf([{ ns: 'llm-deepseek', value: { apiKeyEnv: 'DEEPSEEK_API_KEY' } }]),
  deepseekAccount: {},
};


test('N1 twoLeavesWithEffectiveValue：双叶+生效值 → 行停用 + 诊断点名实测叶数', async () => {
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    settings: settingsOf([
      { ns: 'llm-deepseek', value: { apiKeyEnv: 'DEFAULT_REF' }, schema: TWO_LEAVES_ONE_DEFAULT },
    ]),
  };
  const check = checkNativeEntries(surface).find((entry) => entry.entry.route === 'deepseek-official');
  assert.ok(check?.failed.includes('ref'), '计数核对独立于取值分支：生效值在场也不放行');
  assert.equal(check?.refLeafCount, 2, '核对点名实测叶子数量');
  assert.equal(check?.ref, undefined, '歧义局面不给写入目标');
  const logger = recordingLogger();
  const result = await buildNativeLoginRows({ ...surface, logger });
  assert.equal(result.rows.length, 0, '行停用（修复前 rows=1、disabled=0、零诊断）');
  assert.equal(result.disabled[0]?.refLeafCount, 2, '停用清单带实测叶子数');
  assert.ok(logger.lines.join('\n').includes('2'), '响亮诊断点名实测叶子数');
  const notice = nativeDisabledNotices(result.disabled)[0];
  assert.equal(notice?.outcome, 'warning', '停用对用户可见（warning command_result）');
  assert.ok(notice?.text.includes('deepseek-official'), '可见诊断点名该行');
  assert.ok(notice?.text.includes('2'), '可见诊断点名实测叶子数（修复前零诊断）');
});

test('N1 twoLeavesWithSchemaExpandedValue：真实 Schemastery 默认展开 → 同样停用', async () => {
  const { default: z } = await import('@deepseek-ai/schemastery');
  const schema = z.object({
    apiKeyEnv: z.string().role('credential-ref').default('DEFAULT_REF'),
    alternate: z.string().role('credential-ref'),
  });
  const value = schema({}) as { apiKeyEnv?: unknown };
  assert.equal(value.apiKeyEnv, 'DEFAULT_REF', 'fixture 即真实默认展开：官方 value 自动带 default');
  const schemaJson = schema.toJSON();
  assert.equal(schemaCredentialRefDefault(schemaJson), undefined, 'schema 层面引用归属本就不可证（双叶）');
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    settings: settingsOf([{ ns: 'llm-deepseek', value, schema: schemaJson }]),
  };
  const check = checkNativeEntries(surface).find((entry) => entry.entry.route === 'deepseek-official');
  assert.ok(check?.failed.includes('ref'), '默认展开的生效值绕不过计数核对');
  assert.equal(check?.refLeafCount, 2);
  const result = await buildNativeLoginRows({ ...surface, logger: recordingLogger() });
  assert.equal(result.rows.length, 0, '行停用（修复前 rows=1、零诊断——真实展开恰会触发绕过）');
  const notice = nativeDisabledNotices(result.disabled)[0];
  assert.ok(notice?.text.includes('deepseek-official') && notice?.text.includes('2'), '可见诊断点名行与实测叶数');
});

test('N1 降级合同：schema 不可得 + 生效值在场 → 按已取证单叶合同放行', async () => {
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    settings: settingsOf([{ ns: 'llm-deepseek', value: { apiKeyEnv: 'DEEPSEEK_API_KEY' } }]),
  };
  const result = await buildNativeLoginRows({ ...surface, logger: recordingLogger() });
  assert.equal(result.rows.length, 1, '无法复核计数 ≠ 可证歧义：跟随宿主生效值（登记时点已取证单叶）');
  assert.equal(result.disabled.length, 0, '无实测数可点名 → 不报计数失败');
});

test('N1 降级合同：schema 不可得且无生效值 → 照旧停用（引用事实不可证）', async () => {
  const surface: NativeCheckSurface = {
    ...FULL_SURFACE,
    settings: settingsOf([{ ns: 'llm-deepseek' }]),
  };
  const result = await buildNativeLoginRows({ ...surface, logger: recordingLogger() });
  assert.equal(result.rows.length, 0);
  assert.ok(result.disabled[0]?.failed.includes('ref'));
  assert.equal(result.disabled[0]?.refLeafCount, undefined, 'schema 不可得 → 无实测数可点名');
});

test('N1 单叶不回归：单叶 schema（回退/生效值）照常解析', async () => {
  const fallback = await buildNativeLoginRows({
    ...FULL_SURFACE,
    settings: settingsOf([{ ns: 'llm-deepseek', schema: { apiKeyEnv: refLeaf('DEEPSEEK_API_KEY') } }]),
    logger: recordingLogger(),
  });
  assert.equal(fallback.rows.length, 1, '单叶 + default（无 value）→ 回退成立');
  assert.equal(fallback.rows[0]!.detail, 'DEEPSEEK_API_KEY');
  const effective = await buildNativeLoginRows({
    ...FULL_SURFACE,
    settings: settingsOf([{ ns: 'llm-deepseek', value: { apiKeyEnv: 'USER_REF' }, schema: { apiKeyEnv: refLeaf() } }]),
    logger: recordingLogger(),
  });
  assert.equal(effective.rows.length, 1, '单叶 + 生效值 → 行启用');
  assert.equal(effective.rows[0]!.detail, 'USER_REF', '生效值只回答「写到哪个 ref」');
});

// 启动前重新核对资格。

interface FrameView {
  phase?: string;
  settled?: { outcome: string; message: string; tone: string };
}

function settledFrameOf(frames: Array<Record<string, unknown> & { phase?: string }>): { outcome: string; message: string; tone: string } {
  return (frames.find((frame) => frame.phase === 'closed') as FrameView).settled!;
}

interface FlowWorld {
  bridge: LoginBridge;
  frames: Array<Record<string, unknown> & { phase?: string }>;
  results: Array<{ text: string; outcome?: string }>;
  beginCalls: unknown[];
  recordWrites: string[];
  providers: Record<string, { apiKeyEnv?: string }>;
  /** 测试钩子：baseline 现读（credentials.describeRecord）时触发。 */
  onRecordRead: (() => void) | null;
  /** 测试钩子：quiesce 的 seam cancel 时触发。 */
  onCancel: (() => void) | null;
}

/**
 * flow 臂假体：begin 模拟真实 flow（prompt → 写 record → authorized）——
 * 「不写 record」的断言才有意义；seam cancel 触发 settled 一次性回调（与
 * quiesce 的等待语义对齐）。settings.describe 每次返回 providers 的现值
 * 快照（复验读到的必须是当下状态，不是旧快照）。
 */
function flowWorld(options: { inFlight?: boolean; seamKeys?: string[] } = {}): FlowWorld {
  const frames: Array<Record<string, unknown> & { phase?: string }> = [];
  const results: Array<{ text: string; outcome?: string }> = [];
  const beginCalls: unknown[] = [];
  const recordWrites: string[] = [];
  let settledCallback: ((key: string, settlement: string) => void) | undefined;
  const world: Omit<FlowWorld, 'bridge'> = {
    frames,
    results,
    beginCalls,
    recordWrites,
    providers: { deepseek: {} },
    onRecordRead: null,
    onCancel: null,
  };
  const bridge = new LoginBridge(
    {
      pushControl: (event: PresentationEvent) => frames.push(event.payload as never),
      pushResult: (text, outcome) => results.push({ text, ...(outcome === undefined ? {} : { outcome }) }),
      resolveRow: () => undefined,
      authorization: {
        list: () =>
          (options.seamKeys ?? ['llm-pi-ai/deepseek']).map((key) => ({
            key,
            label: key,
            methods: [{ id: 'api-key', label: 'API Key' }],
            ...(key === 'llm-pi-ai/deepseek' && options.inFlight === true ? { inFlight: true } : {}),
          })),
        begin: async (request: { key: string; interaction: { prompt(prompt: unknown): Promise<string> } }) => {
          beginCalls.push(request);
          await request.interaction.prompt({ kind: 'secret', message: 'Synthetic login key' });
          recordWrites.push(request.key);
          return { status: 'authorized' as const };
        },
        cancel: (key: string) => {
          world.onCancel?.();
          settledCallback?.(key, 'cancelled');
        },
      },
      credentials: {
        describeRecord: async () => {
          world.onRecordRead?.();
          return { configured: false };
        },
      },
      settings: {
        describe: () => [{ ns: 'llm-pi-ai', value: { providers: structuredClone(world.providers) } }],
      } as LoginSettingsSeam,
      logger: recordingLogger(),
      onSettled: (listener) => {
        settledCallback = listener;
        return () => {};
      },
      onRecordUpdated: () => () => {},
      settledWaitMs: 30,
    },
    0,
  );
  return Object.assign(world, { bridge });
}

const DEEPSEEK_FLOW_ROW: LoginRow = {
  identity: { provider: 'deepseek', source: 'llm-pi-ai', refOrKey: 'deepseek', method: 'api-key' },
  kind: 'flow',
  label: 'DeepSeek',
};

test('N2 flowBindingChangedDuringBaseline：baseline 窗口改绑 → 不 begin、不写 record、可见说明', async () => {
  const w = flowWorld();
  w.onRecordRead = () => {
    w.providers.deepseek = { apiKeyEnv: 'LATE_REF' };
  };
  assert.equal(w.bridge.begin(DEEPSEEK_FLOW_ROW), 'started');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'closed'));
  assert.equal(w.beginCalls.length, 0, 'seam begin 未发（修复前 begin=1）');
  assert.equal(w.recordWrites.length, 0, '零 record 写入——不写孤儿 record（修复前 write=1）');
  const settled = settledFrameOf(w.frames);
  assert.equal(settled.message, t('login.list.stale'), '中性「列表已过期」说明');
  assert.equal(settled.tone, 'neutral');
  assert.equal(w.results.at(-1)!.text, t('login.list.stale'), '用户可见说明走 command_result');
});

test('N2 flowBindingChangedDuringQuiesce：在飞交接等待窗口改绑 → 同样拒绝', async () => {
  const w = flowWorld({ inFlight: true });
  w.onCancel = () => {
    w.providers.deepseek = { apiKeyEnv: 'LATE_REF' };
  };
  assert.equal(w.bridge.begin(DEEPSEEK_FLOW_ROW), 'started');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'closed'));
  assert.equal(w.beginCalls.length, 0, '交接等待之后、begin 之前的复验拦住（修复前 begin=1）');
  assert.equal(w.recordWrites.length, 0, '修复前 write=1');
  assert.equal(settledFrameOf(w.frames).message, t('login.list.stale'));
});

test('N2 复验不误伤：窗口内未改绑 → 照常 begin、flow 真跑', async () => {
  const w = flowWorld();
  assert.equal(w.bridge.begin(DEEPSEEK_FLOW_ROW), 'started');
  await waitFor(() => w.beginCalls.length === 1);
  w.bridge.answer('sk-fixture-0');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'closed'));
  assert.equal(w.recordWrites.length, 1, '资格未变 → flow 照跑（复验只拦可确证变化）');
  assert.ok(!JSON.stringify(w.frames).includes('过期'), '不出现「列表已过期」的提前结算');
});


interface RefWorld {
  bridge: LoginBridge;
  frames: Array<Record<string, unknown> & { phase?: string }>;
  results: Array<{ text: string; outcome?: string }>;
  setCalls: Array<{ ref: string; value: string }>;
  /** 官方 ns 的生效值段（测试改写它来模拟 prompt 窗口内的外部变化）。 */
  official: { apiKeyEnv?: string };
  /** 官方 ns 的 schema（undefined = describe 不携带）。 */
  schema: unknown;
  /** 记录型 logger 的输出行（出站脱敏的日志面）。 */
  logs: string[];
}

/** key 臂假体：settings.describe 每次返回官方 ns 的现值快照。 */
function refWorld(options: { official?: { apiKeyEnv?: string }; schema?: unknown } = {}): RefWorld {
  const frames: Array<Record<string, unknown> & { phase?: string }> = [];
  const results: Array<{ text: string; outcome?: string }> = [];
  const setCalls: Array<{ ref: string; value: string }> = [];
  const refState = new Set<string>();
  const logger = recordingLogger();
  const world: Omit<RefWorld, 'bridge'> = {
    frames,
    results,
    setCalls,
    logs: logger.lines,
    official: options.official ?? { apiKeyEnv: 'REF' },
    schema: options.schema,
  };
  const bridge = new LoginBridge(
    {
      pushControl: (event: PresentationEvent) => frames.push(event.payload as never),
      pushResult: (text, outcome) => results.push({ text, ...(outcome === undefined ? {} : { outcome }) }),
      resolveRow: () => undefined,
      credentials: {
        describeRecord: async () => ({ configured: false }),
        describe: async (ref: string) => ({ configured: refState.has(ref), source: 'file', writable: true }),
        set: async (ref: string, value: string) => {
          setCalls.push({ ref, value });
          refState.add(ref);
        },
      },
      settings: {
        describe: () => [
          {
            ns: 'llm-deepseek',
            value: structuredClone(world.official),
            ...(world.schema === undefined ? {} : { schema: structuredClone(world.schema) }),
          },
        ],
      } as LoginSettingsSeam,
      logger,
      onSettled: () => () => {},
      onRecordUpdated: () => () => {},
    },
    0,
  );
  return Object.assign(world, { bridge });
}

const OFFICIAL_ROW: LoginRow = {
  identity: { provider: 'deepseek', source: 'llm-deepseek', refOrKey: 'official' },
  kind: 'reference',
  label: 'DeepSeek',
};

test('N3 keyReboundDuringPrompt：prompt 期间改绑 → 零 set、不投新引用、如实呈现', async () => {
  const w = refWorld();
  assert.equal(w.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'prompting'));
  const prompt = (w.frames.find((frame) => frame.phase === 'prompting') as FrameView & {
    prompt?: { message?: string };
  }).prompt!;
  assert.ok(prompt.message!.includes('REF'), 'prompt 点名的是原目标 REF');
  w.official = { apiKeyEnv: 'NEW_REF' };
  w.bridge.answer('CANARY-NOT-A-REAL-KEY-7291');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'closed'));
  assert.deepEqual(w.setCalls, [], '零 set（修复前 set(REF)=1——答案写进旧目标）');
  const settled = settledFrameOf(w.frames);
  assert.equal(settled.outcome, 'failed');
  assert.equal(settled.tone, 'neutral', '如实中性（零写入不是故障色）');
  assert.equal(settled.message, t('login.ref.recheck_failed', { ref: 'REF' }), '点名 prompt 时的原目标');
  assert.ok(!JSON.stringify(w.results).includes('已写入'), '不报「已写入凭据引用」');
});

test('N3 keyRefRemovedDuringPrompt：绑定消失 → 零 set', async () => {
  const w = refWorld();
  assert.equal(w.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'prompting'));
  w.official = {};
  w.bridge.answer('CANARY-NOT-A-REAL-KEY-7292');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'closed'));
  assert.deepEqual(w.setCalls, [], '绑定已消失 → 零写入（修复前 set(REF)=1）');
  assert.equal(settledFrameOf(w.frames).message, t('login.ref.recheck_failed', { ref: 'REF' }));
  assert.equal(settledFrameOf(w.frames).tone, 'neutral');
});

test('N3 keySchemaBecameAmbiguousDuringPrompt：schema 变双叶且值被删 → 零 set', async () => {
  const w = refWorld({ schema: { apiKeyEnv: refLeaf('DEFAULT_REF') } });
  assert.equal(w.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'prompting'));
  w.schema = TWO_LEAVES_ONE_DEFAULT;
  w.official = {};
  w.bridge.answer('CANARY-NOT-A-REAL-KEY-7293');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'closed'));
  assert.deepEqual(w.setCalls, [], '重解析不可证单叶 → 零写入，绝不改投那只 default（修复前 set(REF)=1）');
  assert.equal(settledFrameOf(w.frames).message, t('login.ref.recheck_failed', { ref: 'REF' }));
});

test('N3 keyUnresolvedBeforePrompt（对照）：资格失效在 begin 前 → prompt0/set0', async () => {
  const w = refWorld({ official: {} });
  assert.equal(w.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'closed'));
  assert.equal(w.setCalls.length, 0);
  assert.equal(w.frames.some((frame) => frame.phase === 'prompting'), false, '无引用名不发题');
  assert.equal(settledFrameOf(w.frames).message, t('login.ref.unresolved'));
  assert.equal(settledFrameOf(w.frames).tone, 'neutral');
});

test('N3 复验不误伤：prompt 期间未变化 → 照常写入并点名当前 ref', async () => {
  const w = refWorld();
  assert.equal(w.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'prompting'));
  w.bridge.answer('sk-fixture-1');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'closed'));
  assert.deepEqual(w.setCalls, [{ ref: 'REF', value: 'sk-fixture-1' }], '重核通过 → 照常写');
  assert.equal(settledFrameOf(w.frames).outcome, 'authorized');
  assert.equal(settledFrameOf(w.frames).message, t('login.ref.written', { ref: 'REF' }), '成功文案点名当前 ref');
});


test('A1 target-changed 日志：新绑定等于完整答案时零泄漏', async () => {
  // 引用名来自 settings 输入，没有类型或过滤保证它与已答明文隔离；这条
  // 诊断内插旧/新引用名，若不过 `#redact` 就是自造的泄漏面（实测）。
  const secret = 'L12_SYNTHETIC_ANSWER_9341';
  const w = refWorld();
  assert.equal(w.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'prompting'));
  w.official = { apiKeyEnv: secret };
  w.bridge.answer(secret);
  await waitFor(() => w.frames.some((frame) => frame.phase === 'closed'));
  assert.deepEqual(w.setCalls, [], '重核失败 → 零写入');
  const logText = w.logs.join('\n');
  assert.ok(!logText.includes(secret), `日志不得含明文：${logText}`);
  assert.ok(logText.includes('target changed during prompt'), '仍能读出「目标变了、写入已丢弃」');
  assert.ok(!JSON.stringify(w.frames).includes(secret), '帧不得含明文');
  assert.ok(!JSON.stringify(w.results).includes(secret), '结果不得含明文');
});

test('A1 target-changed 日志：新绑定等于答案后缀时同样零泄漏', async () => {
  const secret = 'L12_SYNTHETIC_ANSWER_9342';
  const suffix = secret.slice(-8);
  const w = refWorld();
  assert.equal(w.bridge.begin(OFFICIAL_ROW), 'started');
  await waitFor(() => w.frames.some((frame) => frame.phase === 'prompting'));
  w.official = { apiKeyEnv: suffix };
  w.bridge.answer(secret);
  await waitFor(() => w.frames.some((frame) => frame.phase === 'closed'));
  assert.deepEqual(w.setCalls, [], '重核失败 → 零写入');
  const logText = w.logs.join('\n');
  assert.ok(!logText.includes(secret), '日志不得含明文');
  assert.ok(!logText.includes(suffix), `日志不得含后缀片段：${logText}`);
  assert.ok(logText.includes('target changed during prompt'), '可确证事实仍可读');
});
