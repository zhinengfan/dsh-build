import type { LoginCredentialsSeam, LoginRow, LoginSettingsSeam } from './login.js';
export type NativeChannel = 'key' | 'account';
/** 逐 provider 的可证映射行（每一项都是启动核对的对象）。 */
export interface NativeProviderEntry {
    channel: NativeChannel;
    /** 模型路由名（`ctx.llm.listProviders()` 的 id 段）。 */
    route: string;
    /** key 通道：引用所在 settings 命名空间。 */
    ns?: string;
    /** key 通道：pi-ai 目录 id。 */
    catalogId?: string;
    /** 账号通道：seam flow key（挂载即注册）。 */
    flowKey?: string;
    /**
     * 账号通道入场参数（`'web'`）。本片不实现
     * `startSignIn`（接管），参数在表里钉死备好。
     */
    loginSource?: 'web';
}
/** 已取证映射表（新增原生适配器 = 在此加行 + 补核对项；未登记的路由由
 * 差集守卫检出， 13f）。 */
export declare const NATIVE_PROVIDER_ENTRIES: readonly NativeProviderEntry[];
/** 核对所需的宿主活面（duck 型；全部可缺席——缺席即核对不过，停用）。 */
export interface NativeCheckSurface {
    /** `ctx.llm`（路由注册表；`listProviders` 缺席 = 无法核对路由）。 */
    llm?: {
        listProviders?(): readonly {
            id: string;
        }[];
    };
    /** `ctx.authorization`（seam flow 注册表；pi-ai 目录 id 的可观测代理）。 */
    authorization?: {
        list(): readonly {
            key: string;
        }[];
    };
    settings?: LoginSettingsSeam;
    /** `ctx.deepseekAccount`（账号通道服务在场性；本片只验存在）。 */
    deepseekAccount?: unknown;
}
/** 核对失败的字段 token（诊断点名用；key 通道 route/ref/catalog，账号通道
 * service/flow/route）。 */
export type NativeCheckField = 'route' | 'ref' | 'catalog' | 'service' | 'flow';
export interface NativeEntryCheck {
    entry: NativeProviderEntry;
    ok: boolean;
    failed: NativeCheckField[];
    /** key 通道：解析出的引用名（ref 核对通过才有；写入前仍须现读）。 */
    ref?: string;
    /** key 通道：官方 ns schema 的 credential-ref 实测叶子数（
     * 可证且 ≠1 时携带——停用诊断点名它；schema 不可得时不携带）。 */
    refLeafCount?: number;
    refInvalid?: true;
}
/**
 * 三项启动核对（纯函数；逐行独立核对，任一项对不上 → 该行 `ok: false` 且
 * `failed` 点名字段。读 seam 抛错按对不上算——停用比带病上线安全）。
 */
export declare function checkNativeEntries(surface: NativeCheckSurface): NativeEntryCheck[];
export interface NativeRowsDeps extends NativeCheckSurface {
    /** 引用 configured 状态的 describe 面（可缺席；缺席/读失败 → 该行显式「状态未知」）。 */
    credentials?: LoginCredentialsSeam;
    /** 响亮失败的出口（停用行必留痕：点名行/字段；缺席时静默丢弃不可接受）。 */
    logger: {
        error(line: string): void;
    };
}
/** 停用行（调用方照此响亮失败；`refLeafCount` 仅计数核对失败时携带——
 * deepEqual 友好：不适用时键整体缺席）。 */
export interface NativeDisabledEntry {
    route: string;
    failed: NativeCheckField[];
    refLeafCount?: number;
    refInvalid?: true;
}
export interface NativeRowsResult {
    /** 核对全过的行（当前只有 key 通道；账号行由 buildLoginRows 从 seam flow
     * 产出，本模块不重复产出行）。 */
    rows: LoginRow[];
    /** 停用行及其失败字段（调用方照此响亮失败）。 */
    disabled: NativeDisabledEntry[];
}
/**
 * 停用诊断的统一文案（logger 与用户可见 notice 同键）：计数核对失败时点名实测叶子数量；其余字段失败走 `login.native.check_failed` 点名
 * 行/字段。两类失败并存时两句都给，不丢字段。
 */
export declare function nativeDisabledText(entry: NativeDisabledEntry): string;
/**
 * 核对映射表并产出登录列表的原生行（只读活面 + 响亮失败）。核对不过的行
 * **不出现在列表**（停用），并经 `logger.error` 点名失败的行/字段——绝不
 * 静默退化走 pi-ai 搬运层。行序确定性：key 通道行固定收尾。
 */
export declare function buildNativeLoginRows(surface: NativeRowsDeps): Promise<NativeRowsResult>;
/**
 * 按核对结果摘除被停用的 seam 行：账号行由 `buildLoginRows` 从
 * seam flow 产出，本模块对它只有核对权没有产出权——核对不过时调用方用本
 * 函数把对应账号行从合并列表里摘掉；否则「路由不在而服务+flow 在」的局面
 * 里账号行仍可登，而 `/model` 里选不到该路由——正是 9 点名要杜绝的
 * 「登录了但选不到/用不了」。key 通道行本就只由本模块产出（核对不过不产
 * 出），无行可摘；映射经路由名 → 表项 `flowKey`，只摘 `kind: 'account'`
 * 且 flowKey 命中的行。
 */
export declare function dropNativeDisabledRows(rows: readonly LoginRow[], disabled: NativeRowsResult['disabled']): LoginRow[];
/** 停用行的用户可见呈现：接线层逐条折成一行 warning
 * `command_result`——点名被停用的行（路由名）与失败字段（原因）。停用不
 * 得只进 logger：那等于「行悄悄消失，无解释」。 */
export interface NativeDisabledNotice {
    text: string;
    outcome: 'warning';
}
export declare function nativeDisabledNotices(disabled: NativeRowsResult['disabled']): NativeDisabledNotice[];
/**
 * seam flow key（`llm-pi-ai/<id>`）→ pi-ai 目录 id 集（差集守卫的「pi-ai
 * 目录」可观测来源；flow 按 catalog provider 注册）。
 */
export declare function piAiCatalogIdsFromSeam(entries: readonly {
    key: string;
}[]): string[];
/**
 * 差集守卫：`ctx.llm.listProviders()` 减去 pi-ai 目录与本表已登记的全部
 * 路由（key 通道 + 账号通道——「本表已登记的账号路由」连同 key 路由一起
 * 由表扣除）。返回的每一条都是一个**未被映射表覆盖的原生路由**：宿主新增
 * 原生适配器时非空，测试据此变红并点名该路由名。
 */
export declare function unclaimedNativeRoutes(routes: readonly string[], piAiCatalogIds: readonly string[], entries?: readonly NativeProviderEntry[]): string[];
