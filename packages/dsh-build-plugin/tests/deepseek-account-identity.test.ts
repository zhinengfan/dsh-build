/**
 * 账号臂身份界定 + watch 生命周期（反例 / 的回归）。
 *
 * 宿主可观测语义（lib/index.js， 取证）：`getState` 返回
 * `this.attempt?.view`——failed/cancelled/expired 保留，已有 grant 的
 * succeeded 也保留；下一次 `startSignIn` 先 `await previous.done` 再建新
 * attempt（活跃相则幂等加入、保留原 attempt 身份）；`watch` 首帧先 yield
 * `getState`。因此「订阅先读到旧终态、而 startSignIn 仍在等 previous.done」
 * 是可达相序——本文件钉死：旧 attempt 的残留快照不得结算/折帧本桥
 * 终态后 watch 生命周期终结、外部 attempt 零出站。
 *
 * 假体只复刻上述宿主语义（无网络、无真实 OAuth——真机红线禁止）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';
import type { Logger } from '@deepseek-ai/cordis';

import { setUiLocale, t } from '../src/i18n.js';
import { AccountLoginBridge } from '../src/login-account.js';
import type { AccountViewLike, DeepSeekAccountSeam } from '../src/login-account.js';
import type { LoginRow } from '../src/login.js';
import type { PresentationEvent } from '../src/types.js';

setUiLocale('zh');

// 宿主式假账号服务（终态保留 + previous.done 等待 + watch 首帧 getState）

const ACTIVE_PHASES: readonly string[] = ['initializing', 'waiting-browser', 'exchanging', 'committing'];

type AttemptPhase = NonNullable<AccountViewLike['attempt']>['phase'];

function viewAt(
  phase: AttemptPhase | null,
  id: string,
  overrides: { status?: AccountViewLike['status']; errorCode?: 'network' | 'protocol' | 'expired' | 'storage'; authorizeUrl?: string } = {},
): AccountViewLike {
  return {
    status: overrides.status ?? 'signed-out',
    links: { usageUrl: 'https://platform.deepseek.com/usage', topUpUrl: 'https://platform.deepseek.com/top_up' },
    attempt:
      phase === null
        ? null
        : {
            id,
            phase,
            ...(overrides.authorizeUrl === undefined ? {} : { authorizeUrl: overrides.authorizeUrl }),
            ...(overrides.errorCode === undefined ? {} : { errorCode: overrides.errorCode }),
          },
  };
}

class HostShapedAccount implements DeepSeekAccountSeam {
  view: AccountViewLike;
  startSignInCalls = 0;
  cancelCalls: string[] = [];
  /** 每次 watch 订阅收到的 signal（终结判据：aborted）。 */
  readonly watchSignals: AbortSignal[] = [];
  /** watch 生成器是否已走完 finally（订阅终结判据）。 */
  watchEnded = false;
  private listener: ((view: AccountViewLike) => void) | null = null;

  constructor(initial: AccountViewLike) {
    this.view = initial;
  }

  async getState(): Promise<AccountViewLike> {
    return this.view;
  }

  async startSignIn(
    _client: { readonly version: string; readonly locale: string; readonly timezoneOffsetSeconds: number },
    _callbackOrigin: string,
    _loginSource: 'web' | 'desktop',
  ): Promise<AccountViewLike> {
    this.startSignInCalls += 1;
    const phase = this.view.attempt?.phase;
    if (phase !== undefined && ACTIVE_PHASES.includes(phase)) {
      return this.view; // 活跃相：宿主幂等加入（retains the original attempt's identity）
    }
    if (phase !== undefined) await Promise.resolve(); // 宿主先 await previous.done 再建新 attempt
    this.emit(viewAt('initializing', 'attempt-new'));
    return this.view;
  }

  async cancelSignIn(id: string): Promise<AccountViewLike> {
    this.cancelCalls.push(id);
    return this.view;
  }

  async signOut(): Promise<AccountViewLike> {
    return this.view;
  }

  async *watch(signal: AbortSignal): ReturnType<DeepSeekAccountSeam['watch']> {
    this.watchSignals.push(signal);
    const queue: AccountViewLike[] = [];
    let wake: (() => void) | null = null;
    this.listener = (view: AccountViewLike) => {
      queue.push(view);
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
      queue.push(await this.getState()); // 宿主 watch 首帧先 yield getState（含保留的旧终态）
      while (!signal.aborted) {
        if (queue.length === 0) {
          await new Promise<void>((resolveWake) => {
            wake = resolveWake;
          });
          if (signal.aborted) return;
        }
        const next = queue.shift();
        if (next !== undefined) yield { type: 'snapshot', state: next };
      }
    } finally {
      this.watchEnded = true;
      this.listener = null;
      signal.removeEventListener('abort', onAbort);
    }
  }

  /** 推一次状态变化（watch 快照流的唯一驱动面）。 */
  emit(view: AccountViewLike): void {
    this.view = view;
    this.listener?.(view);
  }
}


const ACCOUNT_ROW: LoginRow = {
  identity: { provider: 'deepseek', source: 'deepseek-account-platform', refOrKey: 'default', method: 'browser' },
  kind: 'account',
  label: 'DeepSeek',
};
const WEB_PORT = 55833;

interface IdentityHarness {
  bridge: AccountLoginBridge;
  account: HostShapedAccount;
  frames: Array<Record<string, unknown> & { phase?: string }>;
  results: Array<{ text: string; outcome?: string }>;
}

function makeIdentityHarness(initial: AccountViewLike): IdentityHarness {
  const frames: Array<Record<string, unknown> & { phase?: string }> = [];
  const results: Array<{ text: string; outcome?: string }> = [];
  const account = new HostShapedAccount(initial);
  const bridge = new AccountLoginBridge(
    {
      pushControl: (event: PresentationEvent) => frames.push(event.payload as never),
      pushResult: (text, outcome) => results.push({ text, ...(outcome === undefined ? {} : { outcome }) }),
      deepseekAccount: account,
      webServer: { port: WEB_PORT },
      llm: { listProviders: () => [{ id: 'deepseek-official' }, { id: 'deepseek-account' }] },
      authorization: { list: () => [{ key: 'llm-pi-ai/deepseek' }, { key: 'deepseek-account-platform/default' }] },
      logger: { warn: () => {}, error: () => {}, info: () => {}, debug: () => {} } as never,
    },
    0,
  );
  return { bridge, account, frames, results };
}

async function flushEvents(ms = 20): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

const phasesOf = (h: IdentityHarness): string[] => h.frames.map((frame) => frame.phase ?? '');
const settledOf = (h: IdentityHarness): { outcome: string; message: string; tone: string } => {
  const closed = h.frames.find((frame) => frame.phase === 'closed') as
    | { settled?: { outcome: string; message: string; tone: string } }
    | undefined;
  assert.ok(closed?.settled !== undefined, '存在 closed 结算帧');
  return closed.settled!;
};

async function beginAndWaitStarted(h: IdentityHarness): Promise<void> {
  assert.equal(h.bridge.begin(ACCOUNT_ROW), 'started');
  while (h.account.startSignInCalls === 0) {
    await flushEvents(2);
  }
}


test('an early failure settles once the host identifies this attempt', async () => {
  const h = makeIdentityHarness(viewAt('failed', 'attempt-old'));
  const failed = viewAt('failed', 'attempt-new', { errorCode: 'network' });
  h.account.startSignIn = async () => {
    h.account.emit(failed);
    // The real host can coalesce the initializing and failed snapshots while
    // it is still reading credentials to return the start response.
    await new Promise<void>(resolve => setImmediate(resolve));
    return failed;
  };

  assert.equal(h.bridge.begin(ACCOUNT_ROW), 'started');
  try {
    await flushEvents();
    assert.deepEqual(phasesOf(h), ['closed']);
    assert.deepEqual(settledOf(h), {
      outcome: 'failed',
      message: t('login.account.failed', { reason: t('login.account.error.network') }),
      tone: 'error',
    });
    assert.equal(h.results.length, 1);
  } finally {
    h.bridge.dispose();
  }
});

test('old_terminal_failed：旧 failed 快照不结算本桥，真正的新 attempt 终态被采纳', async () => {
  const h = makeIdentityHarness(viewAt('failed', 'attempt-old', { errorCode: 'protocol' }));
  await beginAndWaitStarted(h);
  await flushEvents(); // 让 watch 首帧（旧终态）与 startSignIn 的 previous.done 等待都走完
  assert.equal(h.account.startSignInCalls, 1);
  // 修复判据①：不提前结算（旧 attempt 的残留终态不是本次的终态）。
  assert.equal(h.bridge.settled, false, '旧 failed 残留快照不得结算本桥');
  // 真正的新 attempt 走完：终态被采纳。
  h.account.emit(viewAt('succeeded', 'attempt-new', { status: 'credential-stored' }));
  await flushEvents();
  assert.equal(h.bridge.settled, true, '本次 attempt 的真终态照常结算');
  const settled = settledOf(h);
  assert.equal(settled.outcome, 'authorized', '采纳的是新 attempt 的 succeeded');
  assert.equal(settled.message, t('login.account.succeeded'));
  // 修复判据②：帧序不出现「旧终态 closed → 新 completing」。
  const phases = phasesOf(h);
  assert.notEqual(phases[0], 'closed', '旧终态不折帧（首帧不是 closed）');
  assert.ok(
    phases.indexOf('closed') > phases.indexOf('completing'),
    `closed 必须在本身份尝试相帧之后（实际帧序：${phases.join('→')}）`,
  );
  assert.equal(h.account.startSignInCalls, 1, '零重入');
});

test('old_terminal_succeeded：旧「本机已存有」快照不提前结算，新 attempt 的 succeeded 才收口', async () => {
  const h = makeIdentityHarness(viewAt('succeeded', 'attempt-old', { status: 'credential-stored' }));
  await beginAndWaitStarted(h);
  await flushEvents();
  assert.equal(h.account.startSignInCalls, 1);
  // 修复判据①：不提前结算——修复前这里已被旧 succeeded 快照锁 done。
  assert.equal(h.bridge.settled, false, '旧 succeeded 残留快照不得结算本桥');
  assert.equal(phasesOf(h).includes('closed'), false, '零 closed 帧（未提前收口）');
  h.account.emit(viewAt('succeeded', 'attempt-new', { status: 'credential-stored' }));
  await flushEvents();
  assert.equal(h.bridge.settled, true);
  const settled = settledOf(h);
  assert.equal(settled.outcome, 'authorized');
  assert.equal(settled.message, t('login.account.succeeded'), '措辞来自本次终态（credential-stored 事实成立）');
  const phases = phasesOf(h);
  assert.notEqual(phases[0], 'closed');
  assert.ok(phases.indexOf('closed') > phases.indexOf('completing'), `帧序：${phases.join('→')}`);
});


test('frames_after_terminal：终态结算后零新增尝试相帧、watch 订阅已终结、外部 attempt 不受理取消', async () => {
  const h = makeIdentityHarness(viewAt(null, 'attempt-new'));
  await beginAndWaitStarted(h);
  await flushEvents();
  h.account.emit(viewAt('waiting-browser', 'attempt-new', { authorizeUrl: 'https://platform.deepseek.com/authorize?x=1' }));
  await flushEvents();
  h.account.emit(viewAt('cancelled', 'attempt-new'));
  await flushEvents();
  assert.equal(h.bridge.settled, true, '本次 attempt 的取消终态照常结算');
  const framesAtClose = h.frames.length;
  assert.equal(phasesOf(h).at(-1), 'closed');
  // 修复判据①：结算时终结本桥的 watch 订阅。
  assert.equal(h.account.watchSignals.length, 1, '只有本桥的一次订阅');
  assert.equal(h.account.watchSignals[0]!.aborted, true, '结算即 abort watch（生命周期终结）');
  await flushEvents();
  assert.equal(h.account.watchEnded, true, 'watch 生成器已走完（订阅终结，不是悬空等待）');
  // 修复判据②：终态后零新增尝试相帧——外部身份的新 attempt 不得重开本模态。
  h.account.emit(
    viewAt('waiting-browser', 'EXTERNAL-ID', { authorizeUrl: 'https://platform.deepseek.com/authorize?external=1' }),
  );
  await flushEvents();
  assert.equal(h.frames.length, framesAtClose, '终态后零新增帧（外部 attempt 不折帧）');
  assert.equal(phasesOf(h).at(-1), 'closed', '浮层不再被外部 attempt 重开');
  assert.equal(h.account.watchSignals.length, 1, '不为外部 attempt 重新订阅');
  // 终态后取消意图不再外发（cancelSignIn 的 id 只属于本次身份）。
  h.bridge.cancel();
  await flushEvents();
  assert.deepEqual(h.account.cancelCalls, [], '已结算的桥不外发 cancelSignIn');
});
