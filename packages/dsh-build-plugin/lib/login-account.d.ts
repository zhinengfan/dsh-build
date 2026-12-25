import type { Logger } from '@deepseek-ai/cordis';
import type { AccountUpdate } from '@deepseek-ai/dsh-deepseek-account';
import type { PresentationEvent } from './types.js';
import type { LoginRow } from './login.js';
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
    readonly phase: 'initializing' | 'waiting-browser' | 'exchanging' | 'committing' | 'succeeded' | 'cancelled' | 'expired' | 'failed';
    readonly authorizeUrl?: string;
    readonly expiresAt?: number;
    readonly errorCode?: AccountErrorCode;
}
/** `AccountView`（types.d.ts:27-31）的 duck 型：无凭据快照。 */
export interface AccountViewLike {
    readonly status: 'signed-out' | 'credential-stored';
    readonly links: {
        readonly usageUrl: string;
        readonly topUpUrl: string;
    };
    readonly attempt: SignInAttemptViewLike | null;
}
/** `ctx.deepseekAccount` 的账号臂消费面（DeepSeekAccount 全签名的子集）。 */
export interface DeepSeekAccountSeam {
    getState(): Promise<AccountViewLike>;
    startSignIn(client: AccountClientMetadataLike, callbackOrigin: string, loginSource: 'web' | 'desktop'): Promise<AccountViewLike>;
    cancelSignIn(id: string): Promise<AccountViewLike>;
    signOut(client: AccountClientMetadataLike): Promise<AccountViewLike>;
    watch(signal: AbortSignal): AsyncIterable<{
        type: AccountUpdate['type'];
        state: AccountViewLike;
    }>;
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
 * `startSignIn`/`signOut` 的 client 元数据（逐字段来源）：
 * - `version`：本插件 package.json 的 version（请求 UI 自报版本，宿主据此
 *   派生 Platform 请求头）；
 * - `locale`：`uiLocale()`（TS i18n 单一事实源；宿主只取主子标选择 wire
 *   locale，'zh'/'en' 即主子标）；
 * - `timezoneOffsetSeconds`：`Date.getTimezoneOffset()` 是「西半球为正的
 *   分钟差」，取负 × 60 得合同要求「格林威治以东为正的秒偏移」。
 * 三个字段都是 UI 事实，**不含任何凭据**（5 的账号臂反例断言之一）。
 */
export declare function accountClientMetadata(): AccountClientMetadataLike;
/** 账号路由名（`ctx.llm.listProviders()` 的 id 段；停用诊断点名的行名）。 */
export declare const ACCOUNT_ROUTE = "deepseek-account";
/** 资格核对所需的宿主活面（全部可缺席；缺席即对应项核对不过）。 */
export interface AccountCheckSurface {
    llm?: {
        listProviders?(): readonly {
            id: string;
        }[];
    };
    authorization?: {
        list(): readonly {
            key: string;
        }[];
    };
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
export declare function accountRowCheckFailedFields(surface: AccountCheckSurface): string[];
export interface AccountLoginBridgeDeps {
    pushControl(event: PresentationEvent): void;
    pushResult(text: string, outcome?: 'success' | 'error' | 'warning'): void;
    /** `ctx.deepseekAccount`（duck 型）；缺席 = 服务项核对不过（停用该行）。 */
    deepseekAccount?: DeepSeekAccountSeam;
    /** `ctx.webServer`（duck 型）；缺席 = 回调承接方缺失（停用该行）。 */
    webServer?: WebServerSeam;
    /** 资格三项核对（判据）所需的宿主活面。 */
    llm?: {
        listProviders?(): readonly {
            id: string;
        }[];
    };
    authorization?: {
        list(): readonly {
            key: string;
        }[];
    };
    logger: Logger;
}
declare const ACCOUNT_ERROR_CODES: readonly ["no-response", "network", "protocol", "expired", "storage", "access-denied", "loopback"];
type AccountErrorCode = (typeof ACCOUNT_ERROR_CODES)[number];
export declare class AccountLoginBridge {
    private readonly deps;
    private revision;
    private launched;
    /** 已呈现终态。实例级幂等：结算呈现至多一次。 */
    private done;
    /**
     * 本次尝试的身份：`startSignIn` 创建/加入的那个 attempt 的 id，
     * null = 尚未确立。宿主 `watch` 是**全局账号视图**（`getState()` 返回
     * `this.attempt?.view`，旧 attempt 的终态——failed/cancelled/expired 与
     * 已有 grant 的 succeeded——都保留），不是「本次登录流」；只有携带本身份
     * 的快照才推进本桥。进行中只消费 watch，发起返回已结算时也可补上本次终态。
     */
    private identityId;
    /** `startSignIn` 已返回（其后返回快照的 attempt.id 是身份的权威基线）。 */
    private startResolved;
    /** 被交接：不再推任何帧/结果（残留快照保持静默，watch 订阅终结）。 */
    private muted;
    /**
     * watch 订阅的生命周期信号。dispose/mute 终结它——宿主合同「ending it
     * never cancels login」（d.ts watch），终结订阅不影响在飞尝试。
     */
    private controller;
    /** 用户表达过取消意图（login-cancel 到达即置位；不撤回）。 */
    private cancelRequested;
    /** 已推的呈现签名（映射相 + 关键字段）；不变不重推（全量快照去重）。 */
    private lastSignature;
    /** 在飞尝试的身份（cancelSignIn 用；watch 快照携带，宿主自派发）。 */
    private attemptId;
    private committing;
    private cancelSent;
    private preStartView;
    constructor(deps: AccountLoginBridgeDeps,
    /** 会话 revision 指针续起点（`CommandBridge.loginRevision`）。 */
    startRevision: number);
    /** 当前 revision（写回判据镜像；只认推送过的帧）。 */
    get loginRevision(): number;
    /** 本次尝试的 seam key（交接判据用；受理即恒定——同 key 交接走 dispose）。 */
    get attemptKey(): string | null;
    /** 是否已呈现终态（被交接判据用）。 */
    get settled(): boolean;
    /**
     * 受理账号行的登录（同步受理，异步 launch）。只收 account 行（路由在
     * lifecycle：账号行进本臂，其余行走 LoginBridge）；重复受理/已结算 →
     * unsupported（在飞重入的幂等加入发生在宿主：对同一活跃相位重复
     * `startSignIn` 直接回当前快照，本臂不拦不排队的正是这一点）。
     */
    begin(row: LoginRow): 'started' | 'unsupported';
    /**
     * 账号臂无 prompt（认证由浏览器承揽）：`login-answer` 到达即 no-op。这
     * 不是一个「待实现」——反例断言钉的是全程无 prompting 帧、无
     * secret 输入，本方法的存在只为 actions 层 union 调用的形状完备。
     */
    answer(_value: string): void;
    cancel(): void;
    private cancelActiveAttempt;
    /** 异 key 交接：静音并终结 watch 订阅（在飞尝试在宿主侧照常跑完）。 */
    mute(): void;
    /** 同 key 交接：同 mute（订阅终结；呈现权移交新桥）。 */
    dispose(): void;
    private eligibilityFailedFields;
    /**
     * callbackOrigin（三道栅栏之三）：**bind 之后实际分配的** `webServer.port`
     * ——不是 config 的 0。getter 在监听建立后恒有值（WebServer activation
     * listens immediately）；读不到按 webserver 项停用。
     */
    private callbackOrigin;
    private launch;
    private runWatch;
    private onView;
    /** 同一相位与提示重复出现时不重推面板。 */
    private pushPhase;
    private finalizeUnavailable;
    private finalizeTerminal;
    /** 推一帧全量快照（revision 自增；写回经注入的 pushControl 完成）。 */
    private pushFrame;
}
export {};
