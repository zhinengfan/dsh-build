/**
 * DeepSeek 账号臂（9/12/19 的 TS 切片）：
 *
 * - `startSignIn` 参数取证：client 三字段（version/locale/timezone）、
 *   `callbackOrigin` = 带**监听后**端口的 loopback origin（不是 config 的
 *   0）、`loginSource === 'web'`；三个参数都不含凭据（5 的账号臂反例）；
 * - watch 快照（唯一状态源）走完 `initializing → waiting-browser →
 *   exchanging → committing → succeeded` 的相位折帧（后两相折成一个
 *   completing）；全程无 prompting 帧、无 secret 输入；
 * - `cancelSignIn(id)` 每次 login-cancel 恰好一个；`committing` 相取消不
 *   中断（宿主结算后返回）；取消后 `credential-stored` → 「已取消，但账号
 *   凭据仍被写入了」；expired 与用户取消可区分；四错误码经 i18n；
 * 资格复验（三项 + webserver）：任一项失败 → 不发起 + 可见诊断；
 *   baseline 等待窗口内路由被摘 → 不发起（位置）；
 * - 账号行登出：`signOut(client)`、本机 grant 删除、API key 引用逐字未变、
 *   文案只陈述「本机已移除」（后台吊销不说成已完成）；登出列表闭合/刷新
 *   复用 / 形态；
 * - `/login deepseek` 直达账号臂（不推列表）；`/model` 能列出
 *   `deepseek-account`；
 * - 全程零 TUI 写入（record/引用/profile/归属标记）。
 *
 * 真机 OAuth（授权页 → 真实 Platform 回调）红线禁止在测试里跑——假托管服务
 * 只断言参数与相位折帧，不代表实际 OAuth 流程已
 * 完成验证。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import type { Logger } from '@deepseek-ai/cordis';

import { setUiLocale, t, uiLocale } from '../src/i18n.js';
import { ACCOUNT_FLOW_KEY, buildLoginListingEvent, buildLoginRows, loginRowId } from '../src/login.js';
import type { LoginRow } from '../src/login.js';
import { buildNativeLoginRows, dropNativeDisabledRows } from '../src/login-native.js';
import { AccountLoginBridge, accountClientMetadata } from '../src/login-account.js';
import type { AccountClientMetadataLike, AccountViewLike, DeepSeekAccountSeam } from '../src/login-account.js';
import { buildLogoutListingEvent, buildLogoutTargets, runLogout } from '../src/login-logout.js';
import type { LogoutExecutorDeps, LogoutSurfaceContext } from '../src/login-logout.js';
import { CommandBridge } from '../src/commands.js';
import type { CommandBridgeOptions, CommandRuntimeLike } from '../src/commands.js';
import { bindTestWindow } from './helpers/window.js';
import { AgentTransitionCoordinator } from '../src/runtime/agent-transition.js';
import type { RuntimeState } from '../src/runtime/state.js';
import { buildModelPickerFlatEvent } from '../src/pickers.js';
import { RESYNC_CONTROL_SEQ } from '../src/types.js';
import type { JsonValue, PresentationEvent } from '../src/types.js';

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

// ── 假托管账号服务（真机 OAuth 红线禁止——只断言参数与折帧）──────────────────

type ViewOverrides = Partial<Pick<AccountViewLike, 'status'>> & {
  phase?: AccountViewLike['attempt'] extends null ? never : NonNullable<AccountViewLike['attempt']>['phase'];
  authorizeUrl?: string;
  expiresAt?: number;
  errorCode?: NonNullable<AccountViewLike['attempt']>['errorCode'];
};

function accountView(overrides: ViewOverrides = {}): AccountViewLike {
  const { phase, authorizeUrl, expiresAt, errorCode, ...rest } = overrides;
  return {
    status: 'signed-out',
    links: { usageUrl: 'https://platform.deepseek.com/usage', topUpUrl: 'https://platform.deepseek.com/top_up' },
    attempt:
      phase === undefined
        ? null
        : {
            id: 'attempt-1',
            phase,
            ...(authorizeUrl === undefined ? {} : { authorizeUrl }),
            ...(expiresAt === undefined ? {} : { expiresAt }),
            ...(errorCode === undefined ? {} : { errorCode }),
          },
    ...rest,
  };
}

type AccountFrame = ReturnType<DeepSeekAccountSeam['watch']> extends AsyncIterable<infer Frame> ? Frame : never;

class FakeAccount implements DeepSeekAccountSeam {
  startSignInCalls: Array<{ client: AccountClientMetadataLike; callbackOrigin: string; loginSource: string }> = [];
  cancelCalls: string[] = [];
  signOutCalls: AccountClientMetadataLike[] = [];
  stateGets = 0;
  view: AccountViewLike = accountView();
  /** getState 的闸门（异步窗口测试用）：挂起状态读以制造异步窗口。 */
  stateGate: Promise<void> | null = null;
  /** signOut 的行为覆盖（缺省翻 signed-out）。 */
  signOutBehavior: 'ok' | 'still-stored' | 'throw' = 'ok';
  private emitter: ((update: AccountFrame) => void) | null = null;

  async getState(): Promise<AccountViewLike> {
    this.stateGets += 1;
    if (this.stateGate !== null) await this.stateGate;
    return this.view;
  }

  async startSignIn(
    client: AccountClientMetadataLike,
    callbackOrigin: string,
    loginSource: 'web' | 'desktop',
  ): Promise<AccountViewLike> {
    this.startSignInCalls.push({ client, callbackOrigin, loginSource });
    if (this.view.attempt === null) this.view = accountView({ phase: 'initializing', status: this.view.status });
    return this.view;
  }

  async cancelSignIn(id: string): Promise<AccountViewLike> {
    this.cancelCalls.push(id);
    return this.view;
  }

  async signOut(client: AccountClientMetadataLike): Promise<AccountViewLike> {
    this.signOutCalls.push(client);
    if (this.signOutBehavior === 'throw') throw new Error('probe: account service rejected signOut');
    if (this.signOutBehavior === 'ok') this.emit(accountView());
    return this.view;
  }

  /** watch：全量快照流（初始快照 + 每次 emit 推一帧）；signal 终结订阅。 */
  async *watch(signal: AbortSignal): AsyncIterable<AccountFrame> {
    const queue: AccountFrame[] = [];
    let wake: (() => void) | null = null;
    this.emitter = (update: AccountFrame) => {
      queue.push(update);
      const w = wake;
      wake = null;
      w?.();
    };
    const onAbort = () => {
      const w = wake;
      wake = null;
      w?.();
    };
    signal.addEventListener('abort', onAbort, { once: true });
    try {
      queue.push({ type: 'snapshot', state: this.view });
      while (!signal.aborted) {
        if (queue.length === 0) {
          await new Promise<void>((resolveWake) => {
            wake = resolveWake;
          });
          if (signal.aborted) return;
        }
        const next = queue.shift();
        if (next !== undefined) yield next;
      }
    } finally {
      signal.removeEventListener('abort', onAbort);
      this.emitter = null;
    }
  }

  /** 推送一次状态变化（watch 快照流的唯一驱动面）。 */
  emit(view: AccountViewLike): void {
    this.view = view;
    this.emitter?.({ type: view.status === 'credential-stored' ? 'credentials-changed' : 'snapshot', state: view });
  }
}


const ACCOUNT_ROW: LoginRow = {
  identity: { provider: 'deepseek', source: 'deepseek-account-platform', refOrKey: 'default', method: 'browser' },
  kind: 'account',
  label: 'DeepSeek',
};
const WEB_PORT = 55829;

interface AccountHarness {
  bridge: AccountLoginBridge;
  account: FakeAccount;
  logger: Logger & { lines: string[] };
  frames: Array<Record<string, unknown> & { phase?: string }>;
  results: Array<{ text: string; outcome?: string }>;
  /** 可变核对面（资格复验的窗口测试改这里）。 */
  routes: { present: boolean };
}

function makeAccountHarness(overrides: {
  deepseekAccount?: FakeAccount | null;
  webServer?: { readonly port: number } | null;
  routePresent?: boolean;
  flowPresent?: boolean;
}): AccountHarness {
  const logger = recordingLogger();
  const frames: Array<Record<string, unknown> & { phase?: string }> = [];
  const results: Array<{ text: string; outcome?: string }> = [];
  const account = overrides.deepseekAccount instanceof FakeAccount ? overrides.deepseekAccount : new FakeAccount();
  const routes = { present: overrides.routePresent ?? true };
  const flowPresent = overrides.flowPresent ?? true;
  const bridge = new AccountLoginBridge(
    {
      pushControl: (event: PresentationEvent) => frames.push(event.payload as never),
      pushResult: (text, outcome) => results.push({ text, ...(outcome === undefined ? {} : { outcome }) }),
      // 显式 null = 服务缺席（资格复验用）；未指定 = 注入本 harness 的假体。
      deepseekAccount: overrides.deepseekAccount === null ? undefined : (overrides.deepseekAccount ?? account),
      webServer: overrides.webServer === null ? undefined : (overrides.webServer ?? { port: WEB_PORT }),
      llm: {
        listProviders: () => (routes.present ? [{ id: 'deepseek-official' }, { id: 'deepseek-account' }] : [{ id: 'deepseek-official' }]),
      },
      authorization: {
        list: () => (flowPresent ? [{ key: 'llm-pi-ai/deepseek' }, { key: ACCOUNT_FLOW_KEY }] : []),
      },
      logger,
    },
    0,
  );
  return { bridge, account, logger, frames, results, routes };
}

interface FrameView {
  phase?: string;
  browser?: { message?: string; canCancel?: boolean; url?: string; expiresAt?: number };
  completing?: { message?: string; canCancel?: boolean };
  settled?: { outcome: string; message: string; tone: string };
}
const frameAt = (h: AccountHarness, phase: string): FrameView =>
  (h.frames.find((frame) => frame.phase === phase) ?? {}) as FrameView;
const settledOf = (h: AccountHarness): { outcome: string; message: string; tone: string } =>
  frameAt(h, 'closed').settled!;

async function beginAndWaitStarted(h: AccountHarness): Promise<void> {
  assert.equal(h.bridge.begin(ACCOUNT_ROW), 'started');
  await waitFor(() => h.account.startSignInCalls.length === 1);
}


test('startSignIn 参数取证：client 三字段、callbackOrigin 用监听后端口、loginSource=web、零凭据', async () => {
  const h = makeAccountHarness({});
  await beginAndWaitStarted(h);
  assert.equal(h.account.startSignInCalls.length, 1, '恰好一次 startSignIn');
  const call = h.account.startSignInCalls[0]!;
  // callbackOrigin 三道栅栏之三：bind 之后实际分配的端口（config 是 0）。
  assert.equal(call.callbackOrigin, `http://127.0.0.1:${WEB_PORT}`);
  assert.notEqual(call.callbackOrigin, 'http://127.0.0.1:0', '绝不把 config 的 port 0 当 origin');
  assert.equal(call.loginSource, 'web', 'owner 2026-10-03 拍板值');
  // client 三字段：version = 插件 package.json 的 version（与盘上清单逐字一致，
  // 防 walk-up 读取漂移）；locale = uiLocale()；timezone 为东八区正 28800（本机
  // 时区可能不同，只断言数字与符号合同）。
  const manifest = JSON.parse(readFileSync(resolve('package.json'), 'utf8')) as { version: string };
  assert.deepEqual(
    Object.keys(call.client).sort(),
    ['locale', 'timezoneOffsetSeconds', 'version'],
    'client 恰好三字段（AccountClientMetadata 合同）',
  );
  assert.equal(call.client.version, manifest.version);
  assert.equal(call.client.locale, uiLocale());
  assert.equal(typeof call.client.timezoneOffsetSeconds, 'number');
  assert.ok(Number.isFinite(call.client.timezoneOffsetSeconds));
  // 三个参数都不含凭据（5 账号臂反例的一半；另一半是「无 prompting 帧」）。
  const serialized = JSON.stringify(call);
  assert.ok(!serialized.includes('sk-'), '参数取证：没有任何 key 形态的值');
  assert.deepEqual(Object.keys(call), ['client', 'callbackOrigin', 'loginSource'], '恰好三个参数');
});

test('answer 是 no-op：全程零 prompting 帧、零 secret 输入（验收 5 账号臂反例）', async () => {
  const h = makeAccountHarness({});
  await beginAndWaitStarted(h);
  h.bridge.answer('sk-fixture-0'); // 账号臂没有 prompt 可答
  h.account.emit(accountView({ phase: 'initializing' }));
  h.account.emit(accountView({ phase: 'waiting-browser', authorizeUrl: 'https://platform.deepseek.com/authorize?x=1' }));
  h.account.emit(accountView({ phase: 'exchanging' }));
  h.account.emit(accountView({ phase: 'committing' }));
  await waitFor(() => (h.frames.at(-1) as FrameView | undefined)?.completing?.canCancel === false);
  h.account.emit(accountView({ phase: 'succeeded', status: 'credential-stored' }));
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  assert.equal(h.frames.some((frame) => frame.phase === 'prompting'), false, '全程无 prompting 帧');
  const allOut = JSON.stringify(h.frames) + JSON.stringify(h.results);
  assert.ok(!allOut.includes('sk-fixture-1'), '明文不进任何呈现面');
  assert.ok(!allOut.includes('should-be-ignored'), '后缀片段同样不进');
});


test('相位折帧：initializing、浏览器、exchange、提交凭据与成功分别回报', async () => {
  const h = makeAccountHarness({});
  await beginAndWaitStarted(h);
  h.account.emit(accountView({ phase: 'initializing' }));
  await waitFor(() => h.frames.length >= 1);
  const init = frameAt(h, 'completing');
  assert.equal(init.completing?.canCancel, true);
  assert.equal(init.completing?.message, t('login.account.initializing'), 'initializing：无 URL 等待的过渡相');
  h.account.emit(
    accountView({ phase: 'waiting-browser', authorizeUrl: 'https://platform.deepseek.com/authorize?x=1', expiresAt: 1728000000 }),
  );
  await waitFor(() => h.frames.some((frame) => frame.phase === 'waiting_browser'));
  const browser = frameAt(h, 'waiting_browser');
  assert.equal(browser.browser?.url, 'https://platform.deepseek.com/authorize?x=1', 'URL 钉住');
  assert.equal(browser.browser?.expiresAt, 1728000000, 'expiresAt 透传');
  assert.equal(browser.browser?.canCancel, true);
  assert.equal(browser.browser?.message, t('login.account.browser'));
  h.account.emit(accountView({ phase: 'exchanging' }));
  await waitFor(() => h.frames.filter((frame) => frame.phase === 'completing').length >= 2);
  const completing = h.frames.filter((frame) => frame.phase === 'completing').at(-1) as FrameView;
  assert.equal(completing.completing?.canCancel, true);
  assert.equal(completing.completing?.message, t('login.account.completing'), 'exchanging → completing 过渡相');
  // 凭据提交单独呈现，按钮不能再取消。
  h.account.emit(accountView({ phase: 'committing' }));
  await waitFor(() => (h.frames.at(-1) as FrameView | undefined)?.completing?.canCancel === false);
  h.account.emit(accountView({ phase: 'succeeded', status: 'credential-stored' }));
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  const settled = settledOf(h);
  assert.equal(settled.outcome, 'authorized');
  assert.equal(settled.tone, 'success');
  assert.equal(settled.message, t('login.account.succeeded'), '成功只说可确证事实（不说「你已登录」）');
  assert.equal(h.results.at(-1)!.outcome, 'success');
  assert.equal(
    h.frames.filter((frame) => frame.phase === 'completing').length,
    3,
    '凭据提交是独立状态',
  );
});

test('取消语义：waiting-browser 每次 login-cancel 恰好一个 cancelSignIn(id)；取消未写入 → 中性「已取消」', async () => {
  const h = makeAccountHarness({});
  await beginAndWaitStarted(h);
  h.account.emit(accountView({ phase: 'initializing' }));
  h.account.emit(accountView({ phase: 'waiting-browser', authorizeUrl: 'https://platform.deepseek.com/authorize?x=2' }));
  await waitFor(() => h.frames.some((frame) => frame.phase === 'waiting_browser'));
  h.bridge.cancel(); // Esc
  await waitFor(() => h.account.cancelCalls.length === 1);
  h.bridge.cancel(); // Ctrl+C during the same cancellation.
  assert.equal(h.account.cancelCalls.length, 1);
  assert.ok(h.account.cancelCalls.every((id) => id === 'attempt-1'), '取消的是在飞尝试的身份');
  h.account.emit(accountView({ phase: 'cancelled' }));
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  const settled = settledOf(h);
  assert.equal(settled.outcome, 'cancelled');
  assert.equal(settled.tone, 'neutral', '无错误色/错误词');
  assert.equal(settled.message, t('login.cancelled.plain'));
  // 取消不触发二次 startSignIn（幂等加入语义，不走 cancel-wait-rebegin）。
  assert.equal(h.account.startSignInCalls.length, 1);
});

test('写入凭据期间不取消，实际成功后呈现凭据已保存', async () => {
  const h = makeAccountHarness({});
  await beginAndWaitStarted(h);
  h.account.emit(accountView({ phase: 'committing' }));
  await waitFor(() => (h.frames.at(-1) as FrameView | undefined)?.completing?.canCancel === false);
  h.bridge.cancel();
  assert.deepEqual(h.account.cancelCalls, []);
  h.account.emit(accountView({ phase: 'succeeded', status: 'credential-stored' }));
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  assert.equal(settledOf(h).outcome, 'authorized');
  assert.equal(settledOf(h).message, t('login.account.succeeded'));
});

test('取消后凭据未出现（真取消）：中性「已取消」；基线已 stored 的取消不归因写入', async () => {
  // 真取消：凭据没出现。
  const h1 = makeAccountHarness({});
  await beginAndWaitStarted(h1);
  h1.account.emit(accountView({ phase: 'waiting-browser', authorizeUrl: 'https://x' }));
  await waitFor(() => h1.frames.some((frame) => frame.phase === 'waiting_browser'));
  h1.bridge.cancel();
  await waitFor(() => h1.account.cancelCalls.length === 1);
  h1.account.emit(accountView({ phase: 'cancelled', status: 'signed-out' }));
  await waitFor(() => h1.frames.some((frame) => frame.phase === 'closed'));
  assert.equal(settledOf(h1).message, t('login.cancelled.plain'));
  // 对照：基线已 credential-stored（重复登录）再取消 → 状态无法归因 → 中性。
  const h2 = makeAccountHarness({});
  h2.account.view = accountView({ status: 'credential-stored' });
  assert.equal(h2.bridge.begin(ACCOUNT_ROW), 'started');
  await waitFor(() => h2.account.startSignInCalls.length === 1);
  h2.account.emit(accountView({ phase: 'cancelled', status: 'credential-stored' }));
  await waitFor(() => h2.frames.some((frame) => frame.phase === 'closed'));
  assert.equal(settledOf(h2).message, t('login.cancelled.plain'), '基线已有凭据的取消不声称「被写入」');
});

test('终态 expired 与用户取消可区分（验收 19）；五错误码经 i18n 键表（tone error）', async () => {
  // expired：专有文案、中性、无错误色。
  const h = makeAccountHarness({});
  await beginAndWaitStarted(h);
  h.account.emit(accountView({ phase: 'waiting-browser', authorizeUrl: 'https://x' }));
  await waitFor(() => h.frames.some((frame) => frame.phase === 'waiting_browser'));
  h.account.emit(accountView({ phase: 'expired' }));
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  const expired = settledOf(h);
  assert.equal(expired.outcome, 'failed');
  assert.equal(expired.tone, 'neutral', '不用错误色说「失败」');
  assert.equal(expired.message, t('login.account.expired'));
  assert.notEqual(expired.message, t('login.cancelled.plain'), 'expired 与用户取消可区分');
  // 五错误码：failed + errorCode → i18n 键表渲染（0.2.1-rc.2 新增 no-response）。
  for (const code of ['no-response', 'network', 'protocol', 'expired', 'storage'] as const) {
    const hc = makeAccountHarness({});
    assert.equal(hc.bridge.begin(ACCOUNT_ROW), 'started');
    await waitFor(() => hc.account.startSignInCalls.length === 1);
    hc.account.emit(accountView({ phase: 'failed', errorCode: code }));
    await waitFor(() => hc.frames.some((frame) => frame.phase === 'closed'));
    const settled = settledOf(hc);
    assert.equal(settled.outcome, 'failed', `code=${code}`);
    assert.equal(settled.tone, 'error', `code=${code}`);
    assert.equal(
      settled.message,
      t('login.account.failed', { reason: t(`login.account.error.${code}`) }),
      `code=${code} 经 i18n 键表渲染`,
    );
  }
});

// 启动前重新核对资格。

test('本机回环不可用与已观察到的浏览器拒绝分别呈现', async () => {
  const local = makeAccountHarness({ webServer: { port: 0 } });
  assert.equal(local.bridge.begin(ACCOUNT_ROW), 'started');
  await waitFor(() => local.frames.some((frame) => frame.phase === 'closed'));
  assert.equal(local.account.startSignInCalls.length, 0);
  assert.equal(settledOf(local).message, t('login.account.error.loopback'));

  const denied = makeAccountHarness({});
  await beginAndWaitStarted(denied);
  denied.account.emit(accountView({ phase: 'failed', errorCode: 'access-denied' }));
  await waitFor(() => denied.frames.some((frame) => frame.phase === 'closed'));
  assert.equal(settledOf(denied).message, t('login.account.error.access-denied'));
});

test('资格复验：路由缺失 → 不发起、可见诊断点名 route、中性结算', async () => {
  const h = makeAccountHarness({ routePresent: false });
  assert.equal(h.bridge.begin(ACCOUNT_ROW), 'started');
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  assert.equal(h.account.startSignInCalls.length, 0, '不发起');
  const expected = t('login.native.check_failed', { row: 'deepseek-account', fields: 'route' });
  assert.equal(settledOf(h).message, expected, '停用诊断点名行/字段');
  assert.equal(settledOf(h).tone, 'neutral');
  assert.deepEqual(h.results, [{ text: expected, outcome: 'warning' }], '可见诊断（不得只进 logger）');
});

test('资格复验：服务/webserver/flow 缺失各自停用并点名字段', async () => {
  for (const [overrides, field] of [
    [{ deepseekAccount: null }, 'service'],
    [{ webServer: null }, 'webserver'],
    [{ flowPresent: false }, 'flow'],
  ] as const) {
    const h = makeAccountHarness({ ...overrides });
    assert.equal(h.bridge.begin(ACCOUNT_ROW), 'started');
    await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
    assert.equal(h.account.startSignInCalls.length, 0, `${field} 缺失 → 不发起`);
    assert.equal(
      settledOf(h).message,
      t('login.native.check_failed', { row: 'deepseek-account', fields: field }),
      `${field} 停用诊断点名`,
    );
    assert.equal(h.results.at(-1)!.outcome, 'warning');
  }
});

test('W15 N2 位置：baseline 等待窗口内路由被摘 → 复验拦下，startSignIn 不发起', async () => {
  const h = makeAccountHarness({});
  let release!: () => void;
  h.account.stateGate = new Promise<void>((resolveGate) => {
    release = resolveGate;
  });
  assert.equal(h.bridge.begin(ACCOUNT_ROW), 'started');
  await waitFor(() => h.account.stateGets >= 1);
  h.routes.present = false; // 窗口内路由被摘
  release();
  await waitFor(() => h.frames.some((frame) => frame.phase === 'closed'));
  assert.equal(h.account.startSignInCalls.length, 0, '所有等待之后、startSignIn 之前再核一次 → 不发起');
  assert.equal(
    settledOf(h).message,
    t('login.native.check_failed', { row: 'deepseek-account', fields: 'route' }),
  );
});


interface LogoutHarness {
  deps: LogoutExecutorDeps & LogoutSurfaceContext;
  account: FakeAccount;
  results: Array<{ text: string; outcome?: string }>;
  logger: Logger & { lines: string[] };
  setCalls: Array<{ ref: string; value: string }>;
  unsetCalls: string[];
  deleteRecordCalls: string[];
  settingsWrites: Array<{ ns: string }>;
}

function makeLogoutHarness(accountState: 'credential-stored' | 'signed-out'): LogoutHarness {
  const logger = recordingLogger();
  const account = new FakeAccount();
  account.view = accountView({ status: accountState });
  const results: Array<{ text: string; outcome?: string }> = [];
  const setCalls: Array<{ ref: string; value: string }> = [];
  const unsetCalls: string[] = [];
  const deleteRecordCalls: string[] = [];
  const settingsWrites: Array<{ ns: string }> = [];
  const deps: LogoutExecutorDeps & LogoutSurfaceContext = {
    credentials: {
      listRecords: async () => [{ key: 'llm-pi-ai/openrouter' }],
      describeRecord: async () => ({ configured: true }),
      describe: async () => ({ configured: true, source: 'file', writable: true }),
      deleteRecord: async (key: string) => {
        deleteRecordCalls.push(key);
      },
      unset: async (ref: string) => {
        unsetCalls.push(ref);
      },
      set: async (ref: string, value: string) => {
        setCalls.push({ ref, value });
      },
    } as never,
    settings: {
      describe: () =>
        [
          { ns: 'llm-pi-ai', value: { providers: {} } },
          { ns: 'llm-deepseek', value: { apiKeyEnv: 'DEEPSEEK_API_KEY' } },
          { ns: 'dsh-build', user: { login: { autoProfiles: {} } } },
        ] as never,
      update: async (ns: string) => {
        settingsWrites.push({ ns });
      },
      mutate: async (ns: string) => {
        settingsWrites.push({ ns });
      },
    } as never,
    deepseekAccount: account,
    pushResult: (text, outcome) => results.push({ text, ...(outcome === undefined ? {} : { outcome }) }),
    logger,
  };
  return { deps, account, results, logger, setCalls, unsetCalls, deleteRecordCalls, settingsWrites };
}

const ACCOUNT_ROW_ID = loginRowId(ACCOUNT_ROW.identity);

test('登出列表：credential-stored 时账号行成行（身份与登录列表同构）；signed-out 不成行', async () => {
  const stored = makeLogoutHarness('credential-stored');
  const targets = await buildLogoutTargets(stored.deps);
  const accountTarget = targets.find((target) => target.type === 'account');
  assert.ok(accountTarget !== undefined, 'credential-stored → 账号行在登出列表');
  assert.equal(loginRowId(accountTarget!.row.identity), ACCOUNT_ROW_ID, '行身份与登录列表同构');
  assert.equal(accountTarget!.row.kind, 'account');
  // signed-out → 不成行。
  const signedOut = makeLogoutHarness('signed-out');
  const empty = await buildLogoutTargets(signedOut.deps);
  assert.equal(empty.some((target) => target.type === 'account'), false, 'signed-out 无可登出账号');
});

test('账号行登出：signOut(client)、本机移除如实呈现、API key 引用逐字未变、零 record/引用/settings 写入', async () => {
  const h = makeLogoutHarness('credential-stored');
  await runLogout(h.deps, ACCOUNT_ROW_ID);
  assert.equal(h.account.signOutCalls.length, 1, '走 signOut（不是 deleteRecord/unset）');
  const client = h.account.signOutCalls[0]!;
  assert.deepEqual(Object.keys(client).sort(), ['locale', 'timezoneOffsetSeconds', 'version'], 'client 元数据三字段');
  assert.deepEqual(h.deleteRecordCalls, [], '零 record 删除');
  assert.deepEqual(h.unsetCalls, [], 'API key 引用逐字未变（unset 不被调用）');
  assert.deepEqual(h.setCalls, [], '引用写入面零调用');
  assert.deepEqual(h.settingsWrites, [], '零 settings 写入（无 profile、无归属标记）');
  const last = h.results.at(-1)!;
  assert.equal(last.outcome, 'success');
  assert.equal(last.text, t('logout.account.removed'), '只陈述「本机已移除」');
  assert.ok(!last.text.includes('已登出平台'), '不声称服务端吊销已完成');
  assert.ok(!last.text.includes('已清除') || last.text.includes('不受影响'), '不声称清掉 key 通道');
});

test('账号行登出：signOut 后仍 credential-stored → 如实报「未能移除」（error）', async () => {
  const h = makeLogoutHarness('credential-stored');
  h.account.signOutBehavior = 'still-stored';
  await runLogout(h.deps, ACCOUNT_ROW_ID);
  const last = h.results.at(-1)!;
  assert.equal(last.outcome, 'error');
  assert.equal(last.text, t('logout.account.still_there'));
});

test('账号行登出：signOut 抛错 / 重读失败 → 如实呈现，不谎称已登出', async () => {
  const h1 = makeLogoutHarness('credential-stored');
  h1.account.signOutBehavior = 'throw';
  await runLogout(h1.deps, ACCOUNT_ROW_ID);
  assert.equal(h1.results.at(-1)!.outcome, 'error');
  assert.equal(h1.results.at(-1)!.text, t('logout.account.failed', { message: 'probe: account service rejected signOut' }));
  // 重读失败臂：listing 的 getState 成功、执行后的重读失败（第二次起抛）。
  const h2 = makeLogoutHarness('credential-stored');
  let stateReads = 0;
  h2.account.getState = async () => {
    stateReads += 1;
    if (stateReads >= 2) throw new Error('probe: state re-read failed');
    return h2.account.view;
  };
  await runLogout(h2.deps, ACCOUNT_ROW_ID);
  assert.equal(h2.results.at(-1)!.outcome, 'warning');
  assert.equal(h2.results.at(-1)!.text, t('logout.account.unconfirmed'));
});

test('登出列表闭合/刷新（W12 F5 / W14 N2 形态）：signOut 后重推全量 listing，账号行消失', async () => {
  const h = makeLogoutHarness('credential-stored');
  const pushed: PresentationEvent[] = [];
  let revision = 3;
  const options: CommandBridgeOptions = {
    displayPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'display_picker', payload: {}, control: true }),
    statusPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'status_picker', payload: {}, control: true }),
    screenModeEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'screen_mode', payload: {}, control: true }),
    expandEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'expand', payload: {}, control: true }),
    rewindPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'rewind_picker', payload: {}, control: true }),
    modelPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'model_picker', payload: {}, control: true }),
    permissionPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'permission_picker', payload: {}, control: true }),
    logoutListingEvent: async () => {
      revision += 1;
      return buildLogoutListingEvent(await buildLogoutTargets(h.deps), revision);
    },
    logoutRun: (rowId) => runLogout(h.deps, rowId),
  };
  const bridge = new CommandBridge((event) => pushed.push(event), () => {}, options);
  // 先开一帧登出列表（含账号行；mode 经生产路径的同一字段置为 logout），
  // Enter 执行账号登出。
  const listing = await options.logoutListingEvent!();
  bridge.advanceLoginRevision(listing);
  pushed.push(listing);
  (bridge as unknown as { loginListingMode: 'login' | 'logout' }).loginListingMode = 'logout';
  await bridge.runLogoutFromListing(ACCOUNT_ROW_ID);
  assert.equal(h.account.signOutCalls.length, 1, 'signOut 已执行');
  const refreshed = pushed.filter((event) => event.kind === 'login_attempt').at(-1);
  assert.ok(refreshed !== undefined, '列表被刷新（不是只推 command_result）');
  const payload = refreshed!.payload as { revision: number; phase: string; list?: { rows: Array<{ kind: string }> } };
  assert.equal(payload.phase, 'listing');
  assert.ok(payload.revision > 3, '刷新帧 revision 递增（Rust 丢帧门）');
  assert.equal(payload.list?.rows.some((row) => row.kind === 'account'), false, '旧「已登录」账号行不滞留');
});

test('登出列表：账号 getState 读失败 → 账号行缺席 + warn 留痕，其余登出目标不受阻断', async () => {
  const h = makeLogoutHarness('credential-stored');
  h.account.getState = async () => {
    throw new Error('probe: account unreadable');
  };
  const targets = await buildLogoutTargets(h.deps);
  assert.equal(targets.some((target) => target.type === 'account'), false, '读失败 ≠ 成行');
  assert.ok(targets.length > 0, '其余登出目标（官方 key 行等）仍在');
  assert.ok(
    h.logger.lines.some((line) => line.includes('account getState failed')),
    '读失败留痕（不静默）',
  );
});


const OFFICIAL_KEY_ROW: LoginRow = {
  identity: { provider: 'deepseek', source: 'llm-deepseek', refOrKey: 'official' },
  kind: 'reference',
  label: 'DeepSeek',
  detail: 'DEEPSEEK_API_KEY',
};

interface DirectHarness {
  bridge: CommandBridge;
  pushed: PresentationEvent[];
  beginCalls: string[];
}

function makeDirectHarness(rows: LoginRow[]): DirectHarness {
  const pushed: PresentationEvent[] = [];
  const beginCalls: string[] = [];
  let revision = 0;
  const options: CommandBridgeOptions = {
    displayPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'display_picker', payload: {}, control: true }),
    statusPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'status_picker', payload: {}, control: true }),
    screenModeEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'screen_mode', payload: {}, control: true }),
    expandEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'expand', payload: {}, control: true }),
    rewindPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'rewind_picker', payload: {}, control: true }),
    modelPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'model_picker', payload: {}, control: true }),
    permissionPickerEvent: () => ({ seq: RESYNC_CONTROL_SEQ, kind: 'permission_picker', payload: {}, control: true }),
    loginListingEvent: async () => {
      revision += 1;
      return buildLoginListingEvent(rows, revision, '');
    },
    loginBegin: (rowId: string) => {
      beginCalls.push(rowId);
      return 'started';
    },
  };
  const runtime: CommandRuntimeLike = {
    list: () => [],
    register: () => () => false,
    execute: async () => undefined,
  };
  const bridge = new CommandBridge(
    (event) => pushed.push(event),
    () => {},
    options,
  );
  return { bridge, pushed, beginCalls };
}

async function submitLogin(h: DirectHarness, line: string): Promise<void> {
  await h.bridge.execute(
    { commands: { list: () => [], register: () => () => false, execute: async () => undefined }, on: () => () => false } as never,
    { id: 'agent-1' } as never,
    line,
  );
}

test('/login deepseek 直达账号臂：startSignIn 的行被受理、不推列表（key 备选臂不从词进入）', async () => {
  const h = makeDirectHarness([ACCOUNT_ROW, OFFICIAL_KEY_ROW]);
  await submitLogin(h, '/login deepseek');
  assert.deepEqual(h.beginCalls, [ACCOUNT_ROW_ID], '固定直达账号行（多目标不让用户选）');
  assert.equal(
    h.pushed.some((event) => event.kind === 'login_attempt'),
    false,
    '不推 listing（不走「多目标先列出让用户选」）',
  );
  // 大小写不敏感仍成立。
  const h2 = makeDirectHarness([ACCOUNT_ROW, OFFICIAL_KEY_ROW]);
  await submitLogin(h2, '/login DeepSeek');
  assert.deepEqual(h2.beginCalls, [ACCOUNT_ROW_ID]);
});

test('/login deepseek 且账号行不在列（核对停用被摘）→ 落回通用规则，绝不把直达词改投 key 行', async () => {
  // 账号行被摘后仍多目标（官方 key 行 + pi-ai 引用行）：直达词不改投 key 行，
  // 落回「多目标先列出让用户选」。
  const piAiRef: LoginRow = {
    identity: { provider: 'deepseek', source: 'llm-pi-ai', refOrKey: 'deepseek' },
    kind: 'reference',
    label: 'deepseek',
  };
  const h = makeDirectHarness([OFFICIAL_KEY_ROW, piAiRef]);
  await submitLogin(h, '/login deepseek');
  assert.deepEqual(h.beginCalls, [], '不把直达词改投 key 备选臂');
  assert.equal(h.pushed.filter((event) => event.kind === 'login_attempt').length, 1, '推列表让用户选');
});

test('/login deepseek 只剩一条 key 行（账号不在列）→ 显式开列表，绝不直达 key（W18 R3）', async () => {
  // 账号行缺席且通用规则命中单目标（官方 key 行）：固定直达不生效——若落回
  // 「单目标直达」，`/login deepseek` 会静默改投 key 行（反例）。
  const h = makeDirectHarness([OFFICIAL_KEY_ROW]);
  await submitLogin(h, '/login deepseek');
  assert.deepEqual(h.beginCalls, [], '零 begin(key)（直达词不改投官方 key 行）');
  assert.equal(h.pushed.filter((event) => event.kind === 'login_attempt').length, 1, '显式开可用行列表');
});

test('/login deepseek 账号停用 + 只剩一条官方 key 行（生产行组合）→ 零 begin(key)、开列表', async () => {
  // 生产组合取证：路由 deepseek-account 不在 listProviders（账号停用）
  // 而 seam flow 与官方路由/ref 合格 → buildLoginRows 产出账号行、
  // dropNativeDisabledRows 把它摘掉，列表只剩一条官方 key 行。
  const compositionLogs: string[] = [];
  const surface = {
    authorization: {
      list: () => [
        { key: ACCOUNT_FLOW_KEY, label: 'DeepSeek', methods: [{ id: 'browser', label: 'Browser' }] },
        { key: 'llm-pi-ai/deepseek', label: 'DeepSeek', methods: [{ id: 'api-key', label: 'API Key' }] },
      ],
    },
    settings: {
      describe: () =>
        [
          { ns: 'llm-deepseek', value: { apiKeyEnv: 'API_KEY_REF' }, schema: { meta: { role: 'credential-ref' } } },
          { ns: 'llm-pi-ai', value: { providers: {} } },
        ] as never,
    },
    credentials: {
      describeRecord: async () => ({ configured: false }),
      describe: async () => ({ configured: false, writable: true, source: 'file' }),
    } as never,
    llm: { listProviders: () => [{ id: 'deepseek-official' }] },
    deepseekAccount: {},
    logger: { error: (line: string) => compositionLogs.push(line) } as never,
  };
  const native = await buildNativeLoginRows(surface);
  const loginRows = await buildLoginRows(surface);
  assert.ok(loginRows !== null, 'authorization 在场 → 行可构建');
  const merged = dropNativeDisabledRows([...loginRows, ...native.rows], native.disabled);
  assert.equal(merged.length, 1, '生产组合：账号行被摘，只剩一条官方 key 行');
  assert.equal(merged[0]!.kind, 'reference');
  assert.ok(compositionLogs.length > 0, '停用诊断留痕（生产组合响亮失败）');
  const h = makeDirectHarness(merged);
  await submitLogin(h, '/login deepseek');
  assert.deepEqual(h.beginCalls, [], '零 begin(key)（绝不把直达词改投官方 key 行）');
  assert.equal(h.pushed.filter((event) => event.kind === 'login_attempt').length, 1, '显式开可用行列表（key 行只从列表进入）');
});

test('通用规则不变松：非 deepseek 的多目标仍先列表、单目标仍直达', async () => {
  const acmeFlow: LoginRow = {
    identity: { provider: 'acme', source: 'llm-pi-ai', refOrKey: 'acme', method: 'api-key' },
    kind: 'flow',
    label: 'acme',
  };
  const acmeNative: LoginRow = {
    identity: { provider: 'acme', source: 'acme-cloud', refOrKey: 'official' },
    kind: 'reference',
    label: 'acme',
  };
  // 多目标（不同 source 的两行都命中）：先列表，不猜。
  const h1 = makeDirectHarness([acmeFlow, acmeNative]);
  await submitLogin(h1, '/login acme');
  assert.deepEqual(h1.beginCalls, []);
  assert.equal(h1.pushed.filter((event) => event.kind === 'login_attempt').length, 1);
  // 单目标：直达。
  const h2 = makeDirectHarness([acmeNative]);
  await submitLogin(h2, '/login acme');
  assert.deepEqual(h2.beginCalls, [loginRowId(acmeNative.identity)]);
});


test('/model 的 provider 目录能列出 deepseek-account（扁平列表含该路由的模型）', async () => {
  const ctx = {
    get: (name: string) =>
      name === 'llm'
        ? {
            listProviders: () => [{ id: 'deepseek-official', name: 'DeepSeek' }, { id: 'deepseek-account', name: 'DeepSeek' }],
            listModels: async (provider: string) =>
              provider === 'deepseek-account'
                ? [{ provider: 'deepseek-account', id: 'deepseek-chat', name: 'DeepSeek Chat' }]
                : [{ provider: 'deepseek-official', id: 'deepseek-chat', name: 'DeepSeek Chat' }],
          }
        : undefined,
  };
  const state = { modelCatalogRevision: 0, transitionCoordinator: new AgentTransitionCoordinator() } as RuntimeState;
  bindTestWindow(state);
  const event = await buildModelPickerFlatEvent(ctx as never, state);
  assert.ok(event);
  assert.equal(event.kind, 'model_picker');
  const models = (event.payload as { models: Array<{ provider: string; id: string }> }).models;
  assert.ok(
    models.some((model) => model.provider === 'deepseek-account' && model.id === 'deepseek-chat'),
    '账号路由的模型进入 /model 扁平列表（宿主挂载即注册的呈现面）',
  );
});


test('全程零 TUI 写入：账号登录（成功）+ 账号登出连跑，record/引用/profile/标记零写入', async () => {
  const h = makeLogoutHarness('signed-out');
  // 登录半场：直接用账号臂桥，deps 的 credentials/settings 是 tripwire 假体
  // 所在的同一对象面（账号臂根本不注入它们——结构性隔离）。
  const bridge = new AccountLoginBridge(
    {
      pushControl: () => {},
      pushResult: () => {},
      deepseekAccount: h.account,
      webServer: { port: WEB_PORT },
      llm: { listProviders: () => [{ id: 'deepseek-account' }] },
      authorization: { list: () => [{ key: ACCOUNT_FLOW_KEY }] },
      logger: h.logger,
    },
    0,
  );
  assert.equal(bridge.begin(ACCOUNT_ROW), 'started');
  await waitFor(() => h.account.startSignInCalls.length === 1);
  h.account.emit(accountView({ phase: 'initializing' }));
  h.account.emit(
    accountView({ phase: 'waiting-browser', authorizeUrl: 'https://platform.deepseek.com/authorize?x=9' }),
  );
  h.account.emit(accountView({ phase: 'exchanging' }));
  h.account.emit(accountView({ phase: 'committing' }));
  h.account.emit(accountView({ phase: 'succeeded', status: 'credential-stored' }));
  await new Promise((resolve) => setTimeout(resolve, 20));
  // 登出半场。
  h.account.stateGate = null;
  await runLogout(h.deps, ACCOUNT_ROW_ID);
  assert.deepEqual(h.deleteRecordCalls, [], '零 record 删除');
  assert.deepEqual(h.unsetCalls, [], '零引用 unset');
  assert.deepEqual(h.setCalls, [], '零引用写入');
  assert.deepEqual(h.settingsWrites, [], '零 settings 写入（无 profile、无归属标记、无自动启用）');
  assert.ok(
    !h.results.some((result) => result.text === t('login.autoenable.all_ok')),
    '账号臂不进自动启用（成功文案是账号臂专有的可确证事实）',
  );
});


test('accountClientMetadata：version 来自插件清单、locale 跟随 uiLocale、时区为秒偏移（东为正）', () => {
  const manifest = JSON.parse(readFileSync(resolve('package.json'), 'utf8')) as { version: string };
  const client = accountClientMetadata();
  assert.equal(client.version, manifest.version);
  assert.equal(client.locale, uiLocale());
  // Date.getTimezoneOffset() 西半球为正；合同要求格林威治以东为正的秒偏移。
  assert.equal(client.timezoneOffsetSeconds, -new Date().getTimezoneOffset() * 60);
});

test('交接卫生：mute/dispose 终结 watch 订阅（终结不取消登录——宿主合同）；已结算后 begin 拒绝', async () => {
  const h = makeAccountHarness({});
  assert.equal(h.bridge.begin(ACCOUNT_ROW), 'started');
  await waitFor(() => h.account.startSignInCalls.length === 1);
  h.bridge.dispose();
  const framesBefore = h.frames.length;
  h.account.emit(accountView({ phase: 'initializing' }));
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.equal(h.frames.length, framesBefore, '被交接的桥保持静默（快照不折帧）');
  assert.equal(h.bridge.begin(ACCOUNT_ROW), 'unsupported', '已受理的桥不再受理第二次');
  assert.equal(h.bridge.attemptKey, ACCOUNT_FLOW_KEY, '同 key 交接判据成立');
});
