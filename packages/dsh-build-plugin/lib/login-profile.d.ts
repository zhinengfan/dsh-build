/**
 * 登录成功自动启用（三条门槛 + 三笔写入四格半成功矩阵）。
 *
 * 只适用于 **pi-ai flow 臂**（`ctx.authorization` 的 `llm-pi-ai/<id>` flow，
 * kind `'flow'`）：登录结算 `authorized` 且三条门槛全过时，写最小 profile
 * `llm-pi-ai.providers.<id> = {}`（启用路由）+ 归属标记
 * `dsh-build.login.autoProfiles.<id> = true`（/logout 回收的判据）。
 * **账号臂不适用**：账号行（`deepseek-account-platform/default`）成功即路由
 * 可用（宿主原生注册），零 TUI 写入、无 profile、无标记、无矩阵——调用方
 * （LoginBridge 成功路径）只对 pi-ai flow 行调进本模块，本模块再按
 * `flowKey` 前缀防御一次；reference 臂（写引用）根本不进 begin 管道。
 *
 * 三条门槛（「登录成功启用」；逐条反例在
 * tests/login-autoenable.test.ts）：
 * ① `authorized` 来自**本次发起**的 `begin()` —— 结构性保证：只在桥自己
 *   `begin()` resolve 的 `finalize('authorized')` 分支调用，绝不订阅
 *   `authorization/settled`（该事件只带 key 无尝试身份，别人的 settled
 *   不触发任何写入）；
 * ② **只有「此前不存在」才自动启用** —— `begin()` 之前的基线读
 *   `describeRecord.configured === false`。 把
 *   早期的「此前不存在**或值不同**」收窄成这一条：宿主
 *   `credentials/record-updated` 对**同值** `modifyRecord` 也发出
 *   （credentials-local 的 modifyRecord 无值比较、写后无条件 notify——
 *   偏差 #2 的「事件等价于值变化」前提被宿主源码直接否定），事件不能当
 *   「值不同」的实证；而「值是否不同」无法安全验证——比较值就得把密钥读
 *   进插件内存，违反 secret 单通道。基线读失败（undefined）→ **fail-closed
 *   零自动写**，如实呈现（不猜）；
 * ③ **写前重读** profile 仍不存在该 provider 键 —— 写前现读
 *   `describe()` 的生效值（不是列表时刻的旧快照）。
 *
 * 三笔写入无共同事务（① credential record 由宿主 flow 写、我们只观察），
 * 四格半成功矩阵逐格文案与恢复动作，任何一格都不报成完全成功/完全失败：
 * - 全成 → success「该凭据已写入，已为你启用该路由」（不说「你已登录」）；
 * - ①成②败 → neutral「凭据已写入，启用未成功」（不写标记——不落假账）；
 * - ②成③败 → neutral「已写入并已启用，启用记录未落笔」（**不回滚** profile
 *   TUI 不持回滚政策；后果如实告知）；
 * - ①失败（authorized 却未能确认 record）→ error「未能确认写入，未启用」。
 * `SETTINGS_CONFLICT`：重读 revision → 重放**恰好一次** → 再失败如实报错
 * （不静默）。撤销自动启用（`revoke`）用 mutate 的 unset 路径 op 删键——
 * `update` 深合并删不掉键，`replace` 会整段重置 ns 的全部 volatile 字段
 * （对 dsh-build 会波及用户语言/启动等设置），unset 恰好删那一格。
 *
 * 撤销的归属证明：unset 删的是**整格** profile，
 * 不证明归属就删会删掉用户手写的字段——所以 `revoke` 先读**原始 user 层**：
 * 归属标记不在 → 不是我们自动启用的，零写入只如实告知；标记在但 profile
 * 段被改写（与 `{}` 严格深比较，判据与 /logout 三分支共用
 * {@link profileSectionStrictlyEmpty}）→ 不动 profile、只清标记、如实呈现。
 * 检查与写入绑定**同一 revision**；`SETTINGS_CONFLICT` 重放前**重跑**归属
 * 检查（不是盲重读后 unset）。删除后**重读生效值**：宿主 unset 在继承层有
 * 值时是「写回继承值」而非删键，操作成功 ≠ 移除成功——仍 configured 就
 * 不得报 removed /「已移除」。
 */
import type { Logger } from '@deepseek-ai/cordis';
/**
 * `ctx.settings` 的写面 duck 型（宿主 dsh-settings 公开面子集； ——
 * 公开面没有 `get(ns)`，读取一律走 `describe()`，`value` 是含 default 与
 * 用户覆写的生效值，`revision` 是 SETTINGS_CONFLICT 判据）。
 */
export interface LoginProfileSettingsSeam {
    describe(): readonly {
        ns: string;
        value?: unknown;
        user?: unknown;
        revision?: number;
    }[];
    update(ns: string, patch: object, expectedRevision?: number): Promise<void>;
    mutate(ns: string, ops: readonly {
        op: 'set' | 'unset';
        path: readonly string[];
        value?: unknown;
    }[], expectedRevision?: number): Promise<void>;
}
/** 一次 authorized 结算递给自动启用的输入（全部由 LoginBridge 观测取证）。 */
export interface LoginAutoEnableInput {
    /** 本次尝试的 seam key（`llm-pi-ai/<catalogId>`；同时也是 credential record key）。 */
    flowKey: string;
    /** pi-ai 目录 id（行身份的 refOrKey 段）。 */
    catalogId: string;
    /**
     * `begin()` 前的基线读：该 record 是否已 configured。门槛②的唯一证据——
     * `false`（此前不存在）才自动启用；`true`（原样已在）不写；读失败
     * `undefined` → fail-closed 零自动写（undefined 不是保守放行）。
     */
    baselineConfigured: boolean | undefined;
    /** authorized 后现读：该 record 是否仍 configured。 */
    nowConfigured: boolean | undefined;
}
/** 自动启用的裁决输出（文案随四格矩阵走；桥直接呈现）。 */
export interface LoginAutoEnableOutcome {
    /** true = 至少 profile 落笔（全成或 ②成③败）；false = 门槛未过或写入未成功。 */
    enabled: boolean;
    /** settled 帧 + command_result 的最终文案（桥用它覆盖默认成功文案）。 */
    message: string;
    tone: 'success' | 'neutral' | 'error';
}
/**
 * 撤销自动启用的**语义**结果（闭合判别）：调用方按它分派
 * 业务分支，**不再比较本地化 message** —— 改文案、换语言、测试替换 message
 * 都不得改变结果分类。取值与 `login.autoenable.revoke*` 文案一一对应；
 * `marker_siblings_unsafe` 对应「写前拒绝、零回收」的裸错误格。
 */
export type LoginRevokeReason = 'revoked' | 'unowned' | 'profile_kept' | 'inherited' | 'ownership_lost' | 'state_unconfirmed' | 'profile_failed' | 'marker_failed' | 'failed' | 'marker_siblings_unsafe';
/** 撤销自动启用的结果（登出面呈现用；本切片只交付模块与测试）。 */
export interface LoginRevokeOutcome {
    /** 语义结果（闭合判别）：**分支判据只读它**。 */
    reason: LoginRevokeReason;
    profileRemoved: boolean;
    markerRemoved: boolean;
    /** 本地化文案：只供呈现/诊断，**不得**用作流程判据。 */
    message: string;
    tone: 'success' | 'neutral' | 'error';
}
/**
 * LoginBridge 成功路径消费的窄面（真实实现是 {@link LoginProfileEnabler}；
 * 测试可注入假体）。桥只在**自己** `begin()` resolve 的 `authorized` 分支、
 * 且行是 pi-ai flow 行时调用——门槛①「authorized 来自本次发起」的结构保证。
 */
export interface LoginAutoEnable {
    run(input: LoginAutoEnableInput): Promise<LoginAutoEnableOutcome>;
    /**
     * 合同：「已登录但未启用」行的只启用补写（零 seam begin、零
     * prompt，只写最小 profile `{}` + 归属标记）。可选：缺席时桥不提供该恢复
     * 入口（降级组合照旧走 begin 路径，绝不猜）。
     */
    enableOnly?(catalogId: string): Promise<LoginAutoEnableOutcome>;
}
export interface LoginProfileDeps {
    settings?: LoginProfileSettingsSeam;
    logger: Logger;
}
export declare class LoginProfileEnabler {
    private readonly deps;
    constructor(deps: LoginProfileDeps);
    /**
     * 三门槛裁决 + 两笔写入 + 四格矩阵文案。绝不抛错（失败归入对应矩阵格，
     * 如实报错不静默）；门槛未过时零写入、文案维持「该凭据已写入」——
     * 不声称启用。
     */
    run(input: LoginAutoEnableInput): Promise<LoginAutoEnableOutcome>;
    /**
     * 「已登录但未启用」行的只启用补写（合同）：record 已在、该
     * provider 的 profile 缺——用户从登录列表选中该行时**只**补写最小 profile
     * `{}` + 归属标记，不发起任何 seam `begin`、不发 prompt。门槛②不适用
     * （这不是「登录成功的自动附随」，是用户对该行的显式选择）；门槛③与
     * 的三态取证**完整**适用：一轮 describe 拿齐「profile 仍不存在」与首笔
     * revision，冲突重放前经 {@link profileRecheck} 重新取证——读不到 → 零
     * 提交零 marker，profile 出现（用户在窗口里自己补了）→ 零提交不认领。
     * 调用方（LoginBridge）负责行资格与「选中时现读 record/profile」；本模块
     */
    enableOnly(catalogId: string): Promise<LoginAutoEnableOutcome>;
    /**
     * 撤销自动启用（归属证明版；归属与内容绑同一份取证）。
     * 先证归属再动手：归属标记不在原始 user 层 → 不是我们自动启用的，零写入、
     * 只如实告知（绝不盲删 profile——unset 删的是整格，会连用户手写字段一起删）。
     * 标记在 → 按 profile 原始 user 段分派：严格 `{}`（与 /logout 三分支共用
     * {@link profileSectionStrictlyEmpty}）→ 整键可删；被改写 → 不动 profile、
     * 只清标记、如实呈现「已保留」。归属取证读**一次** describe（两个 ns 的
     * user 层与 revision 同源），写入各自绑定本 namespace 的 revision；冲突
     * 重放前**重新取证**（归属 + 内容都复检； marker、内容与
     * 重放 revision 出自同一轮可读的 describe，任一读失败/ns 不可得 → 零提交
     * 按「状态不可确认」呈现，绝不「读不出来先放行、再用后来读到的 revision
     * 重放」）。删除后重读生效值——继承层补位时 unset 是「写回
     * 继承值」，此时不得报 removed /「已移除」。
     */
    revoke(catalogId: string): Promise<LoginRevokeOutcome>;
    /**
     * 冲突重放恰好一次的共用写入原语（update 与 unset 两路共用**一套**
     * 三态取证，不写第二套）：首笔绑定调用方本轮取证的 `expectedRevision`；
     * SETTINGS_CONFLICT → 重跑 `recheck()` 三态复检——`pass` 才用**本轮取证
     * 自带的 revision** 重放；`rejected`/`unreadable` 抛
     * {@link LoginGuardRecheckError}，一个字节都不写。绝不「读不出来先放行、
     * 再借后来读到的 revision 重放」，也绝不把读失败当「已缺席」
     * （读不到 ≠ 没有）。
     */
    private writeGuardedOnce;
    /**
     * unset 路径写入（mutate）：`expectedRevision` 与归属取证同一快照；
     * SETTINGS_CONFLICT 重放前**重跑 `recheck`**（三态：取证与重放
     * revision 同一轮）——`rejected`（证据已失效）或 `unreadable`（证据读不到）
     * 都抛 {@link LoginGuardRecheckError} 零写入。
     */
    private unsetGuardedOnce;
    /**
     * 门槛③的写前/重放前复检（三态取证）：一轮 describe 拿齐「profile 仍
     * 不存在」与写入/重放 revision——describe 抛错或 ns 不可得 → `unreadable`
     * （绝不当「不存在」放行）；profile 已出现 → `rejected`（零提交，不认领
     * 用户的 profile）；否则 `pass` + 本轮 revision。
     */
    private profileRecheck;
    /** 事后重读：生效值里该 provider 的 profile 是否仍在（读失败按仍在算）。 */
    private profileEffective;
    /** 事后重读：生效值里归属标记是否仍为 true（读失败按仍在算）。 */
    private markerEffective;
    private describeNs;
    private writeMarker;
}
/**
 * 归属标记的读法（唯一判据）：**原始 user 层**的
 * `login.autoProfiles.<id>` 严格 `=== true`。只认 user 层——我们只写过
 * user 层；继承/组合层的标记不是本工具写的，不能当归属凭据（也绝不为它
 * 发 unset——那会把继承值写回 user 层）。 起导出：/logout 三分支的
 * 归属路由复用本判据（spec 明文「不得写第二套」）。
 */
export declare function markerInUserLayer(login: Record<string, unknown> | undefined, catalogId: string): boolean;
/**
 * 「profile 仍是自动启用写入的原样」的唯一判据：**严格深等于 `{}`**（无自
 * 有键的普通对象；非对象一律 false）。/logout 三分支（后继切片）必须复用
 * 本函数，不得另写第二套比较——两处判据分叉等于归属判定分叉。
 */
export declare function profileSectionStrictlyEmpty(value: unknown): boolean;
