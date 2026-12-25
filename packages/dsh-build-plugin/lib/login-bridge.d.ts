import type { Logger } from '@deepseek-ai/cordis';
import type { PresentationEvent } from './types.js';
import type { LoginAuthorizationSeam, LoginRow, LoginSettingsSeam } from './login.js';
import type { LoginAutoEnable } from './login-profile.js';
/** seam notice（AuthorizationNotice 子集；绝不携带 secret）。 */
export interface LoginNotice {
    message: string;
    url?: string;
    code?: string;
}
/** seam prompt（AuthorizationPrompt 子集；signal 是 flow 撤题信号）。 */
export type LoginPromptRequest = {
    signal?: AbortSignal;
} & ({
    kind: 'text';
    message: string;
    placeholder?: string;
} | {
    kind: 'secret';
    message: string;
    placeholder?: string;
} | {
    kind: 'select';
    message: string;
    options: readonly {
        id: string;
        label: string;
        description?: string;
    }[];
});
/** seam interaction（AuthorizationInteraction 子集）。 */
export interface LoginInteraction {
    notify(notice: LoginNotice): void;
    prompt(prompt: LoginPromptRequest): Promise<string>;
}
/** `AuthorizationRequest` 的 duck 型。 */
export interface LoginBeginRequest {
    key: string;
    method?: string;
    interaction: LoginInteraction;
    signal?: AbortSignal;
}
/** `ctx.authorization` 的尝试面（只读面 + begin/cancel）。 */
export interface LoginBeginAuthorizationSeam extends LoginAuthorizationSeam {
    begin(request: LoginBeginRequest): Promise<{
        status: 'authorized' | 'cancelled';
    }>;
    cancel(key: string): void;
}
/**
 * `ctx.credentials` 的 record 在场面（迟到写入判定只需 configured 位）。
 * key 臂复用同一注入面：`describe`（引用状态，绝不暴露值）与
 * `set`（唯一的写入动作——只写引用）可选，缺席 = key 臂不可用（降级组合
 * 维持 `unsupported`，不谎称可登）。
 */
export interface LoginCredentialsRecordSeam {
    describeRecord(key: string): Promise<{
        configured: boolean;
    }>;
    describe?(ref: string): Promise<{
        configured: boolean;
        source?: string;
        writable: boolean;
    }>;
    set?(ref: string, value: string): Promise<void>;
}
/**
 * 依赖注入（spec：构造参数）。`pushControl` 由接线层组装：先经
 * `CommandBridge.advanceLoginRevision` 写回会话 revision 指针，再走
 * `pushControlNew` 出 native。`onSettled`/`onRecordUpdated` 是两个只带
 * key、无尝试身份的宿主事件订阅面。
 */
export interface LoginBridgeDeps {
    pushControl(event: PresentationEvent): void;
    pushResult(text: string, outcome?: 'success' | 'error' | 'warning'): void;
    resolveRow(rowId: string): LoginRow | undefined;
    authorization?: LoginBeginAuthorizationSeam;
    credentials?: LoginCredentialsRecordSeam;
    /**
     * key 臂现读引用名用（`src/login.ts` 的共享读取：pi-ai profile
     * 走 `readPiAiProfiles`、官方行走 `readNamespaceApiKeyRef`）。缺席时
     * reference 行解析不出引用名 → 如实中性结算（unresolved），绝不猜名。
     */
    settings?: LoginSettingsSeam;
    logger: Logger;
    /** `authorization/settled(key, settlement)` 订阅（在飞重入的一次性等待）。 */
    onSettled(listener: (key: string, settlement: string) => void): () => void;
    /** `credentials/record-updated(key)` 订阅（迟到写入呈现）。 */
    onRecordUpdated(listener: (key: string) => void): () => void;
    /** 在飞重入 settled 等待的有限超时（缺省 10s；测试注入小值）。 */
    settledWaitMs?: number;
    /**
     * 登录成功自动启用（pi-ai flow 臂专用；`src/login-profile.ts`）。
     * 只在**本桥自己** `begin()` resolve 的 `authorized` 分支、且行是
     * `llm-pi-ai` flow 行时调用——门槛①「authorized 来自本次发起」由该结构
     * 保证；账号臂/其它 scope 的行不进本模块（零 TUI 写入）。接线层在
     * `ctx.settings` 在场时构造 `LoginProfileEnabler` 注入；缺席 → undefined
     * （自动启用降级不发生，成功文案维持「该凭据已写入」）。
     */
    autoEnable?: LoginAutoEnable;
}
export declare class LoginBridge {
    #private;
    private readonly deps;
    private revision;
    /** 本次尝试的 seam key；begin 未受理（unsupported）前为 null。 */
    private key;
    private launched;
    /** 已结算（或被交接判死）。实例级幂等：结算呈现至多一次。 */
    private done;
    /** finalize 进行中（cancelled 的重读窗口）；期间 record-updated 不呈现。 */
    private finalizing;
    /** 被新尝试交接：不再推任何帧/结果（残留结算保持静默）。 */
    private muted;
    private baselineConfigured;
    /** 本次尝试的行（自动启用按行身份路由：只有 pi-ai flow 行进 模块）。 */
    private row;
    /**
     * finalize 窗口（done 且 finalizing）内到达的本 key record 变化：
     * 必须留痕——结算呈现完毕后重读补报，不得既不记也不呈现。flush 时清零
     * （窗口内多事件合并为一次补报；之后的走结算后逐事件路径）。
     */
    private recordChangedDuringFinalize;
    private pendingPrompt;
    private controller;
    private disposeRecordWatch;
    constructor(deps: LoginBridgeDeps,
    /** 会话 revision 指针续起点（`CommandBridge.loginRevision`）。 */
    startRevision: number);
    /** 当前 revision（写回判据镜像；只认推送过的帧）。 */
    get loginRevision(): number;
    /** 本次尝试的 seam key（交接判据用；未受理为 null）。 */
    get attemptKey(): string | null;
    /** 是否已结算（被交接判据用）。 */
    get settled(): boolean;
    /**
     * 脱敏集合的规模（只读诊断面；只给计数，绝不暴露模式本身）。原型
     * getter 不进 `JSON.stringify(桥)`——明文仍只在 `#redactions` 里。
     */
    get redactionCount(): number;
    /**
     * 发起一次登录尝试（同步受理）。 reference 行进 key 臂
     * （secret prompt → 只写引用，见 {@link launchReference}）；写面缺席
     * （降级组合）维持 `unsupported`。flow/account 行仍走 seam `begin()`。
     */
    begin(rowOrId: LoginRow | string): 'started' | 'unsupported';
    /**
     * `login-answer` 的唯一明文消费点：值恰好使用一次（resolve 进 flow 的
     * prompt resolver），随即清引用 —— 桥不保留明文（secret 不变量）。
     * resolve 前先把值与其全部 ≥4 字后缀登记进本次尝试的脱敏集合——
     * flow 在 resolve 的续体里就可能把值反射进异常/notice/下一题，登记必须
     * 先行。只登记 `secret`/`text` 的答案（用户键入/粘贴的明文，如回调 URL
     * 里的 code）；`select` 的答案是 option id——回传合同值，见 `onPrompt`
     * 的已知例外，登记它会把后续文案里的普通词抹掉。
     */
    answer(value: string): void;
    /**
     * `login-cancel`：prompting 相 = 拒答（`AuthorizationDeclinedError`——
     * 宿主据此把整次尝试结算为 `cancelled`，是「人说不要」不是故障）；
     * 其余相（waiting_browser/completing）= seam `cancel(key)`。
     */
    cancel(): void;
    /**
     * 账号臂相（宿主 `exchanging|committing` → `completing`）。本切片不调用
     * （startSignIn 账号臂是更后的切片）；管道先承载， 接入时复用。
     */
    pushCompleting(message: string): void;
    /**
     * 异 key 交接：新尝试接管呈现权，本桥静音（在飞则继续在 seam 里跑完，
     * 其结算保持静默 —— 帧面无 key 维度，跨尝试交错会误导）。
     */
    mute(): void;
    /**
     * 同 key 交接：呈现权 + 迟到写入订阅一起移交（旧「本次尝试」参照已过期，
     * 该 key 的 record-updated 呈现权归新桥）。脱敏集合一并清空（不跨
     * 尝试、不持久）。
     */
    dispose(): void;
    private launch;
    /**
     * （合同）的「只启用」臂：列表里的 `configured-not-enabled` 行
     * （record 在、该 provider 的 profile 缺），Enter 的合同行为是补写最小
     * profile `{}` + 归属标记，**不重新登录**。行状态不认列表快照、不从
     * rowId 猜——就在选中此刻现读：
     * - record 经 `describeRecord` 现读 configured；profile 经
     *   {@link readPiAiProfilesChecked}（三态）现读；
     * - 只有「configured === true **且** profile 可证缺失」才进本臂；其余
     *   （未登录、读失败、settings/执行器缺席、非 pi-ai flow 行）一律返回
     *   false 照旧走 begin（不确定的状态不写 settings；begin 管道内部另有
     *   门槛②③ fail-closed）；
     * - profile 在选中后已存在 → 零写入、中性如实呈现，也不 begin（该行实际
     *   已是「已登录」）；
     * 补写经 {@link LoginAutoEnable.enableOnly}（门槛③ + 三态取证，
     *   marker 与 profile 绑定）。
     * 呈现与 key 臂同构：一帧 closed 结算 + 一行 command_result（无 record
     * 语义、无 prompt、零 seam begin）。
     */
    private tryEnableOnly;
    private seamInFlight;
    /**
     * flow 行的行资格现读（与 reference 臂的写前现读对仗）。
     * 只拦**可确证**的过期——「资格变了」，不是「读不到」（三态：
     * settings 读失败 / flow list 抛错时不拦，拦错一次就是把用户明确要的
     * 登录挡在门外）：
     * - profile 新带 `apiKeyEnv` → record 无人读（`apiKeyEnv` 遮蔽它），
     *   跑了就是写出孤儿 record；
     * - DeepSeek profile 被删 → 双轴规则本就该由账号行顶替，flow 行已不在
     *   列举语义里；
     * - flow key 已从 seam 撤registered（注册表非空可见时）→ begin 必败，
     *   早拒并说明；
     * 非 pi-ai 的 flow 行（账号行等）不进本判据。
     */
    private flowRowStale;
    /**
     * 过期行的结算：一帧中性「列表已过期」+ 同文案
     * command_result；零 seam begin、零写入。与 {@link finalizeReference}
     * 的「失效行中性结算」同构（outcome failed / tone neutral）。
     */
    private finalizeStaleList;
    /**
     * reference 行的登录路径：现读引用名 → 预检（env 来源/只读源不发题、如实
     * 回报；引用已配置 → 中性现状反馈零写零题， / 合同）→ 的
     * secret prompt 单通道拿明文 → **只** `credentials.set(ref,
     * value)`。不写 pi-ai record、不写 profile、不落归属标记；
     * `SETTINGS_CONFLICT` 与本路径无关（零 settings 写入）。全程不触 seam
     * `begin`（flow 会写 record 无人读——`apiKeyEnv` 遮蔽它）。set 后
     * 重读确认（同款保守：调用成功 ≠ 写入成立）。
     */
    private launchReference;
    /**
     * key 臂的引用名现读（写入前后各一次，不认列表时刻的旧快照）：pi-ai
     * profile 行走 `readPiAiProfiles`（同一套读取），DeepSeek 官方行走
     * `readOfficialKeyRef`—— / 起官方通道的行资格（ns schema 的
     * credential-ref 叶子可证恰好一个）折进同一读取：可证 ≠1 → 不给写入目标。
     * 启动解析据此拦「打开列表后 schema 已变歧义」的局面；answer 后的重核
     * 据此拦「prompt 窗口内改绑/删绑/变歧义」的局面。
     */
    private resolveReferenceRef;
    /** key 臂的 secret prompt：复用 的 prompting 帧与受控 Promise（无
     * signal——本路径没有 flow 撤题，取消只来自用户 Esc/交接）。 */
    private promptReferenceSecret;
    /**
     * key 臂的结算：与 {@link finalize} 同构的呈现（closed 帧 + 一行
     * command_result），无 record 语义——不重读 record、不进自动启用、取消
     * 不做写入核查（set 只在答案之后，取消必然未写入，中性「已取消」即可证）。
     */
    private finalizeReference;
    /**
     * 在飞重入的静默半程：`cancel(key)` → 只监听一次 `authorization/settled`
     * （带有限超时）。残留尝试的这次结算**不产生任何呈现**（新尝试的帧随后
     * 到达）；settled 迟迟不到只报一行 warning，不做等待循环。
     */
    private quiesce;
    private onNotify;
    private onPrompt;
    private onRecordUpdated;
    /** 迟到变化的事实呈现：重读 configured，二选一（变化/已删除），不归因。 */
    private presentLateRecordChange;
    private finalize;
    /**
     * 成功路径接线：authorized 后跑自动启用（三门槛 + 两笔写入 + 四格
     * 矩阵）。只有 pi-ai flow 行进模块（账号臂零 TUI 写入；reference 臂不进
     * begin 管道；其它 scope 无目录 id 可启用）。模块本身绝不抛错，这里再
     * 兜一层：任何意外 → 维持「该凭据已写入」默认文案（不把自动启用的失败
     * 误报成登录失败）。
     */
    private runAutoEnable;
    private readConfigured;
    /** 推一帧全量快照（revision 自增；写回经注入的 pushControl 完成）。 */
    private pushFrame;
}
