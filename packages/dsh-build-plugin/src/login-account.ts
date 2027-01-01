/**
 * DeepSeek 账号臂（`startSignIn` 浏览器流 + 登出
 * `signOut`）。
 *
 * 一方账号登录流（「DeepSeek 一等形态」）：`startSignIn` →
 * PKCE 授权页（`waiting-browser` 相给出 `authorizeUrl`）→ 用户自己的浏览器
 * → 宿主 webServer 的 loopback `/oauth/callback` 回调 → `exchanging`/
 * `committing` → grant 由宿主 flow 经 `session.commit` 落 credentials store。
 * 令牌存储与失败重试都是宿主政策，TUI 不持；本臂**零 TUI 写入**（无
 * record/引用/profile/归属标记，无自动启用）。
 *
 * 状态单源（「账号臂对接」）：**`watch(signal)` 全量快照是唯一
 * 状态源**——`authorization/settled` 对该 key 同样触发但不作状态源（单源不
 * 双听）。快照须先过**身份判据**：宿主 watch 是全局账号视图，只有
 * 属于本次 `startSignIn` 创建/加入的那个 attempt 的快照才推进本桥——旧
 * attempt 的残留终态与外部 attempt 一律忽略（判据不是第二状态源）。相位映射
 * （`SignInAttemptView.phase` → 接口合同）：
 * `initializing`（无 URL 等待）→ 合同 `completing`（「正在发起登录」过渡
 * 相）；`waiting-browser`（`authorizeUrl` + `expiresAt`）→ 合同
 * `waiting_browser`；`exchanging`/`committing` 分别呈现兑换和凭据写入；终态
 * `succeeded|cancelled|expired|failed` → 合同 `closed` settled 帧（错误码
 * `network|protocol|expired|storage` 经 i18n 键表渲染，`expired` 与用户取消
 * 的中性文案可区分—— 19）。
 *
 * 账号臂**不存在 `prompting` 相、无 secret 输入**（认证由浏览器承揽）：
 * `answer()` 是 no-op，全程不推 prompting 帧，`startSignIn` 的三个参数都
 * 不含凭据（测试以反例断言钉死—— 5 的账号臂反例）。
 *
 * 在飞重入是**幂等加入**（宿主 join 语义：joining retains the original
 * attempt's identity，`startSignIn` :811-813）——不走 pi-ai 臂的
 * `cancel → 等 settled → begin`。`Esc`/`Ctrl+C` 在 `waiting-browser` 每次
 * 恰好 emit 一个 `cancelSignIn(id)`（复用 `login-cancel` 动作）；`committing`
 * 相等待凭据写入结算，不发取消请求。
 *
 * 资格复验（位置要求）：入口与「所有等待走完之后、`startSignIn`
 * 之前」各核一次——三项 核对（`ctx.deepseekAccount` 在场 / seam flow
 * `deepseek-account-platform/default` 仍注册 / 路由 `deepseek-account` 仍无
 * 条件注册）复用 映射表的同一实现（{@link checkNativeEntries}，与列表
 * 时刻同一判据），外加本臂的第四项：`ctx.webServer` 在场（回调承接方）。
 * 任一项失败 → 不发起、不开尝试，停用诊断点名行/字段（可见 warning +
 * 一帧中性结算），绝不静默。
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import type { Logger } from '@deepseek-ai/cordis';
import type { AccountUpdate } from '@deepseek-ai/dsh-deepseek-account';
import { RESYNC_CONTROL_SEQ } from './types.js';
import type { JsonValue, LoginAttemptPayload, PresentationEvent } from './types.js';
import { t, uiLocale } from './i18n.js';
import { ACCOUNT_FLOW_KEY } from './login.js';
import type { LoginRow } from './login.js';
import { checkNativeEntries } from './login-native.js';
import type { NativeCheckField } from './login-native.js';


/**
 * `AccountClientMetadata`（dsh-deepseek-account types.d.ts:3-9）的 duck 型：
 * 宿主据此派生 Platform 请求头。
 */
export interface AccountClientMetadataLike {
  /** 请求 UI 的版本（Platform 请求头来源之一）。 */
  readonly version: string;
  /** 活动 UI 语言（宿主只取主子标选择 Platform wire locale）。 */
  readonly locale: string;
  /** 距 UTC 的秒偏移，格林威治以东为正。 */
  readonly timezoneOffsetSeconds: number;
}

/** `SignInAttemptView`（types.d.ts:12-19）的 duck 型。 */
export interface SignInAttemptViewLike {
  readonly id: string;
  readonly phase:
    | 'initializing'
    | 'waiting-browser'
    | 'exchanging'
    | 'committing'
    | 'succeeded'
    | 'cancelled'
    | 'expired'
    | 'failed';
  readonly authorizeUrl?: string;
  readonly expiresAt?: number;
  readonly errorCode?: AccountErrorCode;
}

/** `AccountView`（types.d.ts:27-31）的 duck 型：无凭据快照。 */
export interface AccountViewLike {
  readonly status: 'signed-out' | 'credential-stored';
  readonly links: { readonly usageUrl: string; readonly topUpUrl: string };
  readonly attempt: SignInAttemptViewLike | null;
}

/** `ctx.deepseekAccount` 的账号臂消费面（DeepSeekAccount 全签名的子集）。 */
export interface DeepSeekAccountSeam {
  getState(): Promise<AccountViewLike>;
  startSignIn(
    client: AccountClientMetadataLike,
    callbackOrigin: string,
    loginSource: 'web' | 'desktop',
  ): Promise<AccountViewLike>;
  cancelSignIn(id: string): Promise<AccountViewLike>;
  signOut(client: AccountClientMetadataLike): Promise<AccountViewLike>;
  watch(signal: AbortSignal): AsyncIterable<{ type: AccountUpdate['type']; state: AccountViewLike }>;
}

/**
 * `ctx.webServer` 的只读消费面。`port` 是 **bind 之后实际分配的监听端口**
 * （OS 自分配值；config `port: 0` 只是「请分配」的请求）——`callbackOrigin`
 * 三道栅栏之三的唯一合法来源（dsh-host-webserver index.d.ts:81-82 的
 * getter；宿主 `loginOrigin` 校验只验语法/loopback/非零端口，验不了与真实
 * 监听一致，错配会让浏览器回调搁浅）。
 */
export interface WebServerSeam {
  readonly port?: number;
  readonly host?: string;
  readonly protocol?: string;
}


/**
 * 插件自身的版本号（`package.json` 的 `version`）：从模块文件位置向上找
 * `name === '@dsh-build/tui'` 的清单读取（name 校验防止走进宿主安装树的
 * 清单）。lib/ 与 .test-dist/ 两种编译布局都在 6 跳内命中包根。
 */
function pluginVersion(): string {
  let dir = dirname(fileURLToPath(import.meta.url));
  for (let hops = 0; hops < 6; hops += 1) {
    try {
      const manifest = JSON.parse(readFileSync(join(dir, 'package.json'), 'utf8')) as {
        name?: string;
        version?: string;
      };
      if (manifest.name === '@dsh-build/tui' && typeof manifest.version === 'string') {
        return manifest.version;
      }
    } catch {
      // 非 manifest 或不可读：继续向上。
    }
    const parent = dirname(dir);
    if (parent === dir) break;
    dir = parent;
  }
  return '0.0.0';
}

/**
 * `startSignIn`/`signOut` 的 client 元数据（逐字段来源）：
 * - `version`：本插件 package.json 的 version（请求 UI 自报版本，宿主据此
 *   派生 Platform 请求头）；
 * - `locale`：`uiLocale()`（TS i18n 单一事实源；宿主只取主子标选择 wire
 *   locale，'zh'/'en' 即主子标）；
 * - `timezoneOffsetSeconds`：`Date.getTimezoneOffset()` 是「西半球为正的
 *   分钟差」，取负 × 60 得合同要求「格林威治以东为正的秒偏移」。
 * 三个字段都是 UI 事实，**不含任何凭据**（5 的账号臂反例断言之一）。
 */
export function accountClientMetadata(): AccountClientMetadataLike {
  return {
    version: pluginVersion(),
    locale: uiLocale(),
    timezoneOffsetSeconds: -new Date().getTimezoneOffset() * 60,
  };
}

// 启动前重新核对资格。

/** 账号路由名（`ctx.llm.listProviders()` 的 id 段；停用诊断点名的行名）。 */
export const ACCOUNT_ROUTE = 'deepseek-account';

/** 资格核对所需的宿主活面（全部可缺席；缺席即对应项核对不过）。 */
export interface AccountCheckSurface {
  llm?: { listProviders?(): readonly { id: string }[] };
  authorization?: { list(): readonly { key: string }[] };
  deepseekAccount?: unknown;
  webServer?: unknown;
}

/**
 * 账号行的资格复验： 三项（服务在场 / seam flow 仍注册 / 路由仍注册）
 * **复用 映射表的同一实现**（{@link checkNativeEntries} 的 account 通道
 * 判据——与列表时刻同一判据，不写第二套），外加本臂第四项 webserver 在场。
 * 返回失败字段列表（空 = 合格）；字段 token 直接进
 * `login.native.check_failed` 的 {fields}（'webserver' 是宿主字段，如实点名）。
 */
export function accountRowCheckFailedFields(surface: AccountCheckSurface): string[] {
  const checks = checkNativeEntries({
    llm: surface.llm,
    authorization: surface.authorization,
    deepseekAccount: surface.deepseekAccount,
  });
  const account = checks.find((check) => check.entry.channel === 'account');
  const failed: string[] = [...(account?.failed ?? (['service', 'flow', 'route'] as NativeCheckField[]))];
  if (surface.webServer === undefined) failed.push('webserver');
  return failed;
}


export interface AccountLoginBridgeDeps {
  pushControl(event: PresentationEvent): void;
  pushResult(text: string, outcome?: 'success' | 'error' | 'warning'): void;
  /** `ctx.deepseekAccount`（duck 型）；缺席 = 服务项核对不过（停用该行）。 */
  deepseekAccount?: DeepSeekAccountSeam;
  /** `ctx.webServer`（duck 型）；缺席 = 回调承接方缺失（停用该行）。 */
  webServer?: WebServerSeam;
  /** 资格三项核对（判据）所需的宿主活面。 */
  llm?: { listProviders?(): readonly { id: string }[] };
  authorization?: { list(): readonly { key: string }[] };
  logger: Logger;
}

const ACCOUNT_ERROR_CODES = ['no-response', 'network', 'protocol', 'expired', 'storage', 'access-denied', 'loopback'] as const;
type AccountErrorCode = (typeof ACCOUNT_ERROR_CODES)[number];

/** 终态相（`SignInAttemptView.phase` 合同的四个终态；身份判据用）。 */
const TERMINAL_PHASES: readonly string[] = ['succeeded', 'cancelled', 'expired', 'failed'];

export class AccountLoginBridge {
  private revision: number;
  private launched = false;
  /** 已呈现终态。实例级幂等：结算呈现至多一次。 */
  private done = false;
  /**
   * 本次尝试的身份：`startSignIn` 创建/加入的那个 attempt 的 id，
   * null = 尚未确立。宿主 `watch` 是**全局账号视图**（`getState()` 返回
   * `this.attempt?.view`，旧 attempt 的终态——failed/cancelled/expired 与
   * 已有 grant 的 succeeded——都保留），不是「本次登录流」；只有携带本身份
   * 的快照才推进本桥。进行中只消费 watch，发起返回已结算时也可补上本次终态。
   */
  private identityId: string | null = null;
  /** `startSignIn` 已返回（其后返回快照的 attempt.id 是身份的权威基线）。 */
  private startResolved = false;
  /** 被交接：不再推任何帧/结果（残留快照保持静默，watch 订阅终结）。 */
  private muted = false;
  /**
   * watch 订阅的生命周期信号。dispose/mute 终结它——宿主合同「ending it
   * never cancels login」（d.ts watch），终结订阅不影响在飞尝试。
   */
  private controller: AbortController | null = null;
  /** 用户表达过取消意图（login-cancel 到达即置位；不撤回）。 */
  private cancelRequested = false;
  /** 已推的呈现签名（映射相 + 关键字段）；不变不重推（全量快照去重）。 */
  private lastSignature: string | null = null;
  /** 在飞尝试的身份（cancelSignIn 用；watch 快照携带，宿主自派发）。 */
  private attemptId: string | null = null;
  private committing = false;
  private cancelSent = false;
  private preStartView: AccountViewLike | null = null;

  constructor(
    private readonly deps: AccountLoginBridgeDeps,
    /** 会话 revision 指针续起点（`CommandBridge.loginRevision`）。 */
    startRevision: number,
  ) {
    this.revision = startRevision;
  }

  /** 当前 revision（写回判据镜像；只认推送过的帧）。 */
  get loginRevision(): number {
    return this.revision;
  }

  /** 本次尝试的 seam key（交接判据用；受理即恒定——同 key 交接走 dispose）。 */
  get attemptKey(): string | null {
    return this.launched ? ACCOUNT_FLOW_KEY : null;
  }

  /** 是否已呈现终态（被交接判据用）。 */
  get settled(): boolean {
    return this.done;
  }

  /**
   * 受理账号行的登录（同步受理，异步 launch）。只收 account 行（路由在
   * lifecycle：账号行进本臂，其余行走 LoginBridge）；重复受理/已结算 →
   * unsupported（在飞重入的幂等加入发生在宿主：对同一活跃相位重复
   * `startSignIn` 直接回当前快照，本臂不拦不排队的正是这一点）。
   */
  begin(row: LoginRow): 'started' | 'unsupported' {
    if (this.launched || this.done) return 'unsupported';
    if (row.kind !== 'account') return 'unsupported';
    this.launched = true;
    void this.launch();
    return 'started';
  }

  /**
   * 账号臂无 prompt（认证由浏览器承揽）：`login-answer` 到达即 no-op。这
   * 不是一个「待实现」——反例断言钉的是全程无 prompting 帧、无
   * secret 输入，本方法的存在只为 actions 层 union 调用的形状完备。
   */
  answer(_value: string): void {}

  cancel(): void {
    if (!this.launched || this.done || this.muted || this.committing) return;
    this.cancelRequested = true;
    this.cancelActiveAttempt();
  }

  private cancelActiveAttempt(): void {
    if (!this.cancelRequested || this.cancelSent || this.committing || this.attemptId === null) return;
    this.cancelSent = true;
    void this.deps.deepseekAccount?.cancelSignIn(this.attemptId).catch((error: unknown) => {
      this.deps.logger.warn(`[dsh-build-tui] account login: cancelSignIn failed: ${errorMessage(error)}`);
    });
  }

  /** 异 key 交接：静音并终结 watch 订阅（在飞尝试在宿主侧照常跑完）。 */
  mute(): void {
    this.muted = true;
    this.controller?.abort();
  }

  /** 同 key 交接：同 mute（订阅终结；呈现权移交新桥）。 */
  dispose(): void {
    this.muted = true;
    this.controller?.abort();
  }

  // 内部：launch（资格复验 ×2 → baseline → watch → startSignIn）

  private eligibilityFailedFields(): string[] {
    return accountRowCheckFailedFields(this.deps);
  }

  /**
   * callbackOrigin（三道栅栏之三）：**bind 之后实际分配的** `webServer.port`
   * ——不是 config 的 0。getter 在监听建立后恒有值（WebServer activation
   * listens immediately）；读不到按 webserver 项停用。
   */
  private callbackOrigin(): string | null {
    const server = this.deps.webServer;
    const port = server?.port;
    if (port === undefined || !Number.isInteger(port) || port <= 0 || port > 65535) return null;
    if (server?.protocol !== undefined && server.protocol !== 'http:') return null;
    const host = server?.host ?? '127.0.0.1';
    if (host === '::1') return `http://[::1]:${port}`;
    if (host !== '127.0.0.1' && host !== '::ffff:127.0.0.1') return null;
    return `http://127.0.0.1:${port}`;
  }

  private async launch(): Promise<void> {
    const account = this.deps.deepseekAccount;
    // 入口复验（与列表时刻同一判据的三项 + webserver）。
    let failed = this.eligibilityFailedFields();
    if (failed.length > 0 || account === undefined) {
      this.finalizeUnavailable(failed.length > 0 ? failed : ['service']);
      return;
    }
    // 基线状态（取消后「凭据出现了」的判定基准；读失败 → undefined → 保守）。
    try {
      await account.getState();
    } catch (error) {
      this.deps.logger.warn(`[dsh-build-tui] account login: getState failed: ${errorMessage(error)}`);
    }
    if (this.muted) return;
    // 位置要求：所有等待（baseline 现读）走完之后、真正 startSignIn
    // 之前，用同一判据**再核一次**——窗口里宿主形状可能又变（路由被摘/
    // 服务不在/webserver 没了），发起即撞 protocol 失败或写出不可达回调。
    failed = this.eligibilityFailedFields();
    const origin = this.callbackOrigin();
    if (failed.length > 0) {
      this.finalizeUnavailable(failed);
      return;
    }
    if (origin === null) {
      this.finalizeTerminal('failed', 'loopback');
      return;
    }
    // watch 是唯一状态源：先订阅再入场（initializing 快照不漏；订阅终结
    // 不取消登录——宿主合同）。
    this.controller = new AbortController();
    void this.runWatch(account);
    try {
      // 在飞重入 = 幂等加入（宿主 join 语义）——不走 cancel→settled→begin。
      const started = await account.startSignIn(accountClientMetadata(), origin, 'web');
      if (this.muted || this.done) return;
      this.startResolved = true;
      const attempt = started.attempt;
      if (attempt === null) {
        this.finalizeTerminal('failed', 'protocol');
        return;
      }
      this.identityId = attempt.id;
      const observed = this.preStartView;
      this.preStartView = null;
      this.onView(observed?.attempt?.id === attempt.id && !TERMINAL_PHASES.includes(attempt.phase)
        ? observed : started);
    } catch (error) {
      if (this.muted || this.done) return;
      this.deps.logger.warn(`[dsh-build-tui] account login: startSignIn failed: ${errorMessage(error)}`);
      // 宿主契约里 startSignIn 把错误折进 attempt（failed/protocol）；
      // 走到这里是宿主异常抛出——如实按失败收场，终态细节以 watch 为准。
      this.finalizeTerminal('failed');
    }
  }

  private async runWatch(account: DeepSeekAccountSeam): Promise<void> {
    const signal = this.controller!.signal;
    try {
      for await (const { state } of account.watch(signal)) {
        if (this.muted || this.done) return; // 终态后不再消费快照。
        this.onView(state);
      }
    } catch (error) {
      if (this.muted || this.done) return;
      // watch 流自身异常断流（宿主缺陷）：如实按失败收场，不留悬空模态。
      this.deps.logger.warn(`[dsh-build-tui] account login: watch stream failed: ${errorMessage(error)}`);
      this.finalizeTerminal('failed');
    }
  }


  private onView(view: AccountViewLike): void {
    if (this.done || this.muted) return;
    const attempt = view.attempt;
    if (attempt === null) return;
    if (!this.startResolved) {
      this.preStartView = view;
      return;
    }
    if (attempt.id !== this.identityId) return;
    this.attemptId = attempt.id;
    this.committing ||= attempt.phase === 'committing';
    if (!TERMINAL_PHASES.includes(attempt.phase)) this.cancelActiveAttempt();
    switch (attempt.phase) {
      case 'initializing':
        // 无 URL 等待：completing 过渡相承载（「正在发起登录」），无 browser 段。
        this.pushPhase({ phase: 'completing', completing: { message: t('login.account.initializing'), canCancel: true } });
        break;
      case 'waiting-browser':
        this.pushPhase({
          phase: 'waiting_browser',
          browser: {
            message: t('login.account.browser'),
            canCancel: true,
            ...(attempt.authorizeUrl === undefined ? {} : { url: attempt.authorizeUrl }),
            ...(attempt.expiresAt === undefined ? {} : { expiresAt: attempt.expiresAt }),
          },
        });
        break;
      case 'exchanging':
        this.pushPhase({ phase: 'completing', completing: { message: t('login.account.completing'), canCancel: true } });
        break;
      case 'committing':
        this.pushPhase({
          phase: 'completing',
          completing: { message: t('login.account.committing'), canCancel: false },
        });
        break;
      case 'succeeded':
      case 'cancelled':
      case 'expired':
      case 'failed':
        this.finalizeTerminal(attempt.phase, attempt.errorCode);
        break;
    }
  }

  /** 同一相位与提示重复出现时不重推面板。 */
  private pushPhase(section: { phase: 'waiting_browser' | 'completing' } & Omit<LoginAttemptPayload, 'revision' | 'phase'>): void {
    if (this.done) return; // 终态后零尝试相帧：结算呈现至多一次。
    const signature = JSON.stringify(section);
    if (signature === this.lastSignature) return;
    this.lastSignature = signature;
    this.pushFrame(section);
  }


  private finalizeUnavailable(failed: readonly string[]): void {
    if (this.done) return;
    this.done = true;
    this.controller?.abort(); // 结算即终结订阅生命周期（此处订阅尚未建，防御）。
    if (this.muted) return;
    // 可见诊断（同款）：点名行与失败字段；一帧中性结算关掉将开的模态。
    const message = t('login.native.check_failed', { row: ACCOUNT_ROUTE, fields: failed.join(', ') });
    this.pushFrame({ phase: 'closed', settled: { outcome: 'failed', message, tone: 'neutral' } });
    this.deps.pushResult(message, 'warning');
  }

  private finalizeTerminal(
    phase: 'succeeded' | 'cancelled' | 'expired' | 'failed',
    errorCode?: AccountErrorCode,
  ): void {
    if (this.done) return;
    this.done = true;
    // 结算即终结本次 watch 生命周期：终态后外部 attempt 的快照不
    // 得再驱动本桥（订阅终结；终结订阅不取消登录——宿主合同）。「终态后凭据
    // 又变化」的事实通知属事实呈现通道，账号臂没有注入位，不把它当模态重开。
    this.controller?.abort();
    if (this.muted) return;
    let outcome: 'authorized' | 'cancelled' | 'failed';
    let message: string;
    let tone: 'success' | 'neutral' | 'error';
    if (phase === 'succeeded') {
      outcome = 'authorized';
      message = t('login.account.succeeded');
      tone = 'success';
    } else if (phase === 'cancelled' && !this.committing) {
      outcome = 'cancelled';
      message = t('login.cancelled.plain');
      tone = 'neutral';
    } else if (phase === 'expired') {
      // expired 与用户取消必须可区分：专有文案、中性、无错误色。
      outcome = 'failed';
      message = t('login.account.expired');
      tone = 'neutral';
    } else {
      // failed：错误码经 i18n 键表渲染（未知/缺失码按宿主 catch-all 的
      // protocol 呈现——不编造更具体的理由）。
      const code: AccountErrorCode =
        errorCode !== undefined && ACCOUNT_ERROR_CODES.includes(errorCode) ? errorCode : 'protocol';
      outcome = 'failed';
      message = code === 'access-denied' || code === 'loopback'
        ? t(`login.account.error.${code}`)
        : this.committing && phase === 'cancelled' ? t('login.account.commit_unconfirmed')
        : t('login.account.failed', { reason: t(`login.account.error.${code}`) });
      tone = 'error';
    }
    this.pushFrame({ phase: 'closed', settled: { outcome, message, tone } });
    this.deps.pushResult(message, tone === 'neutral' ? undefined : tone);
  }

  /** 推一帧全量快照（revision 自增；写回经注入的 pushControl 完成）。 */
  private pushFrame(section: Omit<LoginAttemptPayload, 'revision'>): void {
    this.revision += 1;
    const payload: LoginAttemptPayload = { revision: this.revision, ...section };
    this.deps.pushControl({
      seq: RESYNC_CONTROL_SEQ,
      kind: 'login_attempt',
      payload: payload as unknown as JsonValue,
      control: true,
    });
  }
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}
