/**
 * `/logout` 的登出目标集合、删除执行与四行来源矩阵。
 *
 * 目标集合（Target；spec）：scope 为 `llm-pi-ai` 的 record
 * ∪（profile 带 `apiKeyEnv` 且引用 configured 的行）∪（DeepSeek 官方引用行，
 * 引用名取 `llm-deepseek` ns 的 `apiKeyEnv`、缺失回退 schema `credential-ref`
 * 叶子的 `meta.default`）。零行给中性提示；无二次确认。账号行**不**进入本片
 * 的登出集合（`signOut` 是下一片）——分叉点：`buildLogoutTargets` 不读账号
 * 臂，下一片在此追加 account 目标即可，行身份照走 {@link loginRowId}。
 *
 * 「路由读什么就删什么」：profile 带 `apiKeyEnv` 的 provider 其路由读引用
 * （record 被 `apiKeyEnv` 遮蔽， 实测），它的 record **不是**该路由的
 * 登出目标——record 行与引用行对同一 provider 互斥出现。
 *
 * 三分支回收（record 臂；判据全部复用 的现成出口，不写第二套）：
 * - 归属判据 = {@link markerInUserLayer}（只认 user 层标记）；
 * - 「profile 仍是我们写的 `{}`」判据 = {@link profileSectionStrictlyEmpty}；
 * - 分支①/②的 profile/标记 unset 走 {@link LoginProfileEnabler.revoke} ——
 *   同一套语义（绑定取证 revision、SETTINGS_CONFLICT 重放前重跑归属
 *   guard、不过即零写入、事后重读生效值）；分支③零 settings
 *   写入（用户手写的 profile 一个字节不动）。
 *
 * 引用臂四行来源矩阵（逐行；唯一判据是操作后重新 describe 为 configured
 * false，不是 unset 返回成功）：`env` 来源不调用 unset 并如实回报（环境遮
 * 蔽）；`project-env`/`user-env`（.env 回退层）同样不动、报出来源标识；
 * `file` 来源 unset 后必须重新 describe，`.env` 衡位时报新来源标识且**不
 * 得**称「已登出」；`configured: false` 无操作并给中性提示「当前没有该凭
 * 据」。describe 面绝不暴露值（惯例）——「解析为空」用
 * `describe().configured === false` 表达，不经 `resolve()` 把密钥读进插件
 * 内存。
 *
 * （账号行登出， 19）：`AccountView.status === 'credential-stored'`
 * 时账号行进登出集合（第四类目标），登出走 `deepseekAccount.signOut(client)`
 * 宿主删本机 grant 并在后台做服务端吊销（重试是宿主政策， 不受
 * 损），API key 明示保留。它是这条流水线上的**第三个分支**：同一个目标集合
 * 与行身份（与登录列表账号行同构）、同一个「删除后重读实际状态才算数」的
 * 唯一判据；文案不得声称清掉 key 通道、不得把后台吊销说成已完成
 * ——只陈述「本机已移除」。零 TUI 写入（不触 credentials/settings）。
 */
import type { Logger } from '@deepseek-ai/cordis';
import type { LoginRow } from './login.js';
import { LoginProfileEnabler } from './login-profile.js';
import type { DeepSeekAccountSeam } from './login-account.js';
import type { PresentationEvent } from './types.js';
/** `ctx.credentials` 的登出面（describe 绝不暴露值；listRecords 可缺席）。 */
export interface LogoutCredentialsSeam {
    listRecords?(): Promise<readonly {
        key: string;
    }[]>;
    describeRecord(key: string): Promise<{
        configured: boolean;
    }>;
    describe(ref: string): Promise<{
        configured: boolean;
        source?: string;
        writable: boolean;
    }>;
    deleteRecord(key: string): Promise<void>;
    unset(ref: string): Promise<void>;
}
/** `ctx.settings.describe()` 的一条 descriptor（登出面比登录面多读 user/schema）。 */
export interface LogoutSettingsDescriptor {
    ns: string;
    value?: unknown;
    user?: unknown;
    schema?: unknown;
}
/** `ctx.settings` 的登出只读面（删除写入全部经 的 enabler/mutate 路径）。 */
export interface LogoutSettingsSeam {
    describe(): readonly LogoutSettingsDescriptor[];
}
/** 登出目标集合所需的宿主活面（可缺席；缺席走中性降级/空集合/无账号行）。 */
export interface LogoutSurfaceContext {
    credentials?: LogoutCredentialsSeam;
    settings?: LogoutSettingsSeam;
    /**
     * `ctx.deepseekAccount`（账号行登出）；缺席 = 组合未挂账号服务
     * （账号行不成行——signed-out 的组合本就无可登出账号）。
     */
    deepseekAccount?: DeepSeekAccountSeam;
    /** 读失败留痕出口（账号 getState 抛错 ≠ 没有账号凭据：跳过该行并警示）。 */
    logger?: {
        warn(line: string): void;
    };
}
/**
 * （含协调者追加的 listRecords 同族）：目标状态**读不可确认**的哨兵
 * ——settings describe 或 credentials.listRecords 抛错时抛出。「读不到」
 * 绝不降级成「没有 profile / 没有任何登出目标」：删除面零删除并明确告知，
 * 列表面给中性提示，不静默成空列表。
 */
export declare class LogoutTargetsUnreadableError extends Error {
}
/** 一条登出目标（行身份与登录列表共用 `loginRowId`，Rust 原样回显）。 */
export type LogoutTarget = {
    /** 路由读 record（profile 不带 `apiKeyEnv`）——唯一允许 `deleteRecord` 的一支。 */
    type: 'record';
    recordKey: string;
    provider: string;
    row: LoginRow;
} | {
    /** 路由读引用（profile 带 `apiKeyEnv`，或 DeepSeek 官方 key 通道）。 */
    type: 'reference';
    channel: 'pi-ai-profile' | 'deepseek-official';
    provider: string;
    row: LoginRow;
} | {
    /**
     * 路由读宿主账号 grant（`startSignIn` 经 `session.commit` 落库）——
     * 登出走 `signOut`，零 record/引用写读。
     */
    type: 'account';
    provider: 'deepseek';
    row: LoginRow;
};
/**
 * 构建登出目标集合（只读）。与登录列表（`buildLoginRows`）共用同一套行身份
 * 编码与读取路径（`readPiAiProfilesChecked`/`schemaCredentialRefDefault`），
 * 不另写第二套。行序：record 行按 store 键序，引用行按 profile 段键序，DeepSeek
 * 官方行收尾 —— 确定性，跨帧稳定。
 *
 * 读失败（settings describe 或 `listRecords`）**不降级**——抛
 * {@link LogoutTargetsUnreadableError}，删除面零删除、列表面中性提示；
 * 「读不到」绝不等于「没有 profile / 没有任何登出目标」（后者会把被
 * apiKeyEnv 遮蔽的 record 误判为可删，或把读失败静默成空列表）。
 */
export declare function buildLogoutTargets(ctx: LogoutSurfaceContext): Promise<LogoutTarget[]>;
/**
 * 构造 `login_attempt` 的 `phase: 'listing'` 全量快照控制事件（登出列表；
 * 与 `buildLoginListingEvent` 同形，emptyHint/title 用登出文案）。零行给
 * 中性 emptyHint；`title` 必填（Rust 对缺省 title 回退渲染 `/login`，登出
 * 列表不能顶着登录标题）。
 */
export declare function buildLogoutListingEvent(targets: LogoutTarget[], revision: number, filter?: string): PresentationEvent;
/**
 * （listRecords/settings 读失败同族）：目标状态读不可确认时列表面的
 * 中性降级 —— 一行 command_result（`buildLoginUnavailableEvent` 同款），
 * 不开列表：静默空列表等于谎称「当前没有已配置的凭据」。文案与删除面的
 * 「状态不可确认」同一判据。
 */
export declare function buildLogoutUnreadableEvent(): PresentationEvent;
/**
 * （listingUnreadableRefresh）：删除**已执行**后的刷新读取失败 →
 * 递增 revision 的 `closed` 帧。Rust 侧只认 `login_attempt` 的 `closed` 关层、
 * 且 `new_revision <= current` 的帧整帧丢弃——所以 revision 必须递增，只推
 * command_result 会把旧「行状态」帧留在屏上。
 */
export declare function buildLogoutRefreshClosedEvent(revision: number): PresentationEvent;
/**
 * 删除后刷新读取失败的结果行——措辞与 {@link buildLogoutUnreadableEvent}
 * （首开列表的「未做任何更改」）分流：操作已执行，如实交代「改动已完成但列
 * 表读不到，浮层已关闭」。
 */
export declare function buildLogoutRefreshUnreadableEvent(): PresentationEvent;
export interface LogoutExecutorDeps {
    credentials?: LogoutCredentialsSeam;
    settings?: LogoutSettingsSeam;
    /** 的回收执行体（settings 缺席的降级组合可缺席 → 配置半边如实降级）。 */
    enabler?: LoginProfileEnabler;
    /** 账号行登出的执行面（缺席 → 账号行如实报不可用）。 */
    deepseekAccount?: DeepSeekAccountSeam;
    pushResult(text: string, outcome?: 'success' | 'error' | 'warning'): void;
    logger: Logger;
}
/**
 * 执行一次登出：按行 id 对**现算**的目标集合定位（列表打开后状态可能已变；
 * 行身份两表共用 `loginRowId`），record 臂走三分支回收、引用臂走四行来源
 * 矩阵、账号臂走 `signOut`。反馈经 `pushResult` 单一呈现（调用方的
 * execute 结算空手， 同因）。
 */
export declare function runLogout(deps: LogoutExecutorDeps, rowId: string): Promise<void>;
