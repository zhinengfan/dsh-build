import type { LoginAttemptRow, LoginRowStatus, PresentationEvent } from './types.js';
/** 宿主账号臂的 seam flow key（挂载即注册；登入/登出走 startSignIn/signOut）。 */
export declare const ACCOUNT_FLOW_KEY = "deepseek-account-platform/default";
/** pi-ai 适配器的 settings 命名空间（profile 段 `providers.<id>`）。 */
export declare const PI_AI_NS = "llm-pi-ai";
/** `ctx.authorization.list()` 的一条 entry（AuthorizationEntry 形状子集）。 */
export interface LoginAuthorizationEntry {
    /** CredentialKey 联接形（`<scope>/<id>`）。 */
    key: string;
    label: string;
    methods: readonly {
        id: string;
        label: string;
    }[];
    inFlight?: boolean;
}
/** `ctx.authorization` 的只读面。 */
export interface LoginAuthorizationSeam {
    list(): readonly LoginAuthorizationEntry[];
}
/** `ctx.credentials` 的 describe 面（configured/writable，绝不暴露值）。 */
export interface LoginCredentialsSeam {
    describeRecord(key: string): Promise<{
        configured: boolean;
    }>;
    describe(ref: string): Promise<{
        configured: boolean;
        source?: string;
        writable: boolean;
    }>;
}
/** `ctx.settings.describe()` 的一条 descriptor（子集）。 */
export interface LoginSettingsDescriptor {
    ns: string;
    value?: unknown;
    schema?: unknown;
}
/** `ctx.settings` 的只读面。 */
export interface LoginSettingsSeam {
    describe(): readonly LoginSettingsDescriptor[];
}
/**
 * DeepSeek 账号臂的只读状态面（`ctx.deepseekAccount.getState()` 的形状子集；
 * 公开 seam，不读 controller 内部、不建第二真相）。`credential-stored` 只
 * 说明本机存有账号凭据——它是账号行的「已登录」依据，不推断远端有效性；
 * 抛错/缺席由 {@link buildLoginRows} 折成显式「状态未知」。
 */
export interface LoginAccountStateSeam {
    getState(): Promise<{
        readonly status: 'signed-out' | 'credential-stored';
    }>;
}
/** 登录列表构建所需的宿主活面（四者皆可缺席；缺席走中性降级/状态未知）。 */
export interface LoginSurfaceContext {
    authorization?: LoginAuthorizationSeam;
    credentials?: LoginCredentialsSeam;
    settings?: LoginSettingsSeam;
    account?: LoginAccountStateSeam;
}
/** 一条登录列表行的身份四元组（面范围：列表行与按名命令共用）。 */
export interface LoginRowIdentity {
    /** 路由 provider 名（pi-ai 目录 id，或账号臂的 `deepseek`）。 */
    provider: string;
    /** 凭据归属 scope（flow key 的 scope，或 reference 行的 `llm-pi-ai`）。 */
    source: string;
    /** flow 行 = key 的 id 段；reference 行 = profile 的 provider id。 */
    refOrKey: string;
    /** flow 行的 method id；reference 行缺席。 */
    method?: string;
}
/**
 * 身份 → 稳定 id。推导规则：每段 `encodeURIComponent` 后以 `:` 联接——编码
 * 保证段内不出现分隔符（编码可逆、联接单射），推导是纯函数，因此同一次
 * 会话内跨帧稳定。段取值来自 credentialKey 语法段与 flow 自报的 method id，
 * 不携带任何凭据值。
 */
export declare function loginRowId(identity: LoginRowIdentity): string;
/** `loginRowId` 的逆变换；畸形 id（本模块不产出）返回 null，调用方跳过。 */
export declare function decodeLoginRowId(id: string): LoginRowIdentity | null;
/** 登录列表的一行（内部形态；`toLoginRowDto` 折成合同 §1 的 DTO）。 */
export interface LoginRow {
    identity: LoginRowIdentity;
    kind: 'flow' | 'reference' | 'account';
    /** 主行文本（provider 名）。 */
    label: string;
    /** 次行文本（方法/来源）。 */
    detail?: string;
    /** 该行可确证/不可确证的状态（见模块头「状态语义」）。 */
    status?: LoginRowStatus;
}
/** 折成合同 §1 的 `list.rows` DTO（id 由身份推导，detail/status 缺席即省略）。 */
export declare function toLoginRowDto(row: LoginRow): LoginAttemptRow;
/** profile 段的读出形态（登出目标集合复用同一读取路径，故导出）。 */
export interface PiAiProfile {
    /** profile 段存在（`providers.<id>` 在 describe().value 里）。 */
    profileExists: boolean;
    /** 生效引用名：value 的 apiKeyEnv 优先，缺失回退 schema credential-ref
     * 叶子的 meta.default（11 的读取路径）；两者皆缺 → undefined。 */
    apiKeyEnv?: string;
    /** Invalid explicit binding: keep apiKeyEnv='' as a shadowing sentinel so
     * record-based consumers never mistake this profile for an unbound route. */
    refInvalid?: true;
}
export declare function schemaCredentialRefDefault(schema: unknown): string | undefined;
/**
 * schema 里 `role: 'credential-ref'` 叶子的实测数量（计数核对
 * 的地基）。schema 不可得（describe 未携带该字段）→ undefined——与「可证
 * 零叶」分道：前者是**不可观测**（降级组合），后者是**可证不合格**；两者的
 * 处置合同见 {@link readOfficialKeyRef}。
 */
export declare function countCredentialRefLeaves(schema: unknown): number | undefined;
/**
 * pi-ai profile 子树的 `apiKeyEnv` schema 回退：只认
 * `providers` dict 的**条目模板**——即每个 provider 的 profile 段共享的那
 * 个 schema 节点——里名为 `apiKeyEnv` 的 `credential-ref` 叶子 default。
 *
 * 为什么不做 ns 级全树深搜：`providers` 是 dict，llm-pi-ai 的 schema 是
 * **全部 provider 共享**的模板；在全 ns schema 上深搜 `credential-ref`
 * （旧路径直接过 {@link schemaCredentialRefDefault}），宿主任一版本往
 * schema 里加任何一个带 default 的 credential-ref 字段（不必是 apiKeyEnv），
 * 该 default 就会扩散给**所有**没写 apiKeyEnv 的 profile——所有 provider
 * 的引用行与 key 臂写入目标都指到同一个 ref：跨 provider 扩散 = 写错目标
 * （探针实证）。因此回退只在 profile 子树内按字段名取叶；找不到就
 * undefined，绝不落任何共享默认值。
 */
export declare function schemaPiAiProfileApiKeyEnvDefault(schema: unknown): string | undefined;
/**
 * profile 段读取的三态形态：「读到」「明确没有」「读失败」
 * 必须可区分——读失败（`settings.describe()` 抛错）绝不等于「没有 profile」。
 * 登出删除路径（`src/login-logout.ts`）据 `readable` fail-closed：把空 Map
 * 当「没有」会删掉被 apiKeyEnv 遮蔽、路由根本不读的 record（探针
 * `settingsReadFailsWithReference`：用户没登出，备用凭据却没了）。
 */
export interface PiAiProfilesRead {
    /**
     * true = 读到（含「明确没有」——seam 缺席或无该 ns 是组合级事实，照旧按
     * 无 profile 降级）；false = describe 抛错，profile 状态不可确认。
     */
    readable: boolean;
    /** readable 时为 profile 段；unreadable 时为空 Map（仅占位，先看 readable）。 */
    profiles: Map<string, PiAiProfile>;
}
/** profile 段读取的唯一实现（三态）；display 面经
 * {@link readPiAiProfiles} 消费其降级视图，删除面必须消费完整三态。 */
export declare function readPiAiProfilesChecked(settings: LoginSettingsSeam | undefined): PiAiProfilesRead;
/** 读 `llm-pi-ai` 的 profile 段；settings 缺席/无该 ns → 空 Map（无 profile）。
 * （登出目标集合与引用名现读复用同一路径，不写第二套读取。
 * 作为 {@link readPiAiProfilesChecked} 的 display 降级视图——读失败
 * 在此仍呈现为空 Map（列表 fail-open），删除面必须直接用三态版本。） */
export declare function readPiAiProfiles(settings: LoginSettingsSeam | undefined): Map<string, PiAiProfile>;
/**
 * 构建登录列表行（只读）。`ctx.authorization` 缺失 → 返回 null（调用方给
 * 中性降级）；credentials 缺失/读失败 → 该行状态显式为 `unknown`（不省略、
 * 不冒充未配置），账号状态经 `ctx.account.getState()` 读取。
 * 行序：flow/account 行按 `list()` 注册序 × method 序，reference 行按
 * profile 段键序 —— 确定性，跨帧稳定。
 */
export declare function buildLoginRows(ctx: LoginSurfaceContext, _state?: unknown): Promise<LoginRow[] | null>;
/**
 * 登录列表行序（反馈）：可用的行优先，未配置/未登录/
 * 状态未知在后。**稳定**分组——组内保持调用方给的相对序（flow 注册序 ×
 * method 序、reference profile 键序），行身份与相对序都不被改写，因此
 * `/login <provider>` 的精确命中集与 Enter 回传的 id 完全不受影响。
 *
 * 只在这里排一次：Rust 的呈现层按载荷序渲染（合同「载荷序 = 展示序」），
 * 不做第二遍排序，避免多处排序给出不同顺序。
 */
export declare function orderLoginRows(rows: readonly LoginRow[]): LoginRow[];
/**
 * 构造 `login_attempt` 的 `phase: 'listing'` 全量快照控制事件（合同 §1）：
 * `seq` 用 RESYNC_CONTROL_SEQ 哨兵、`control: true`。零行给中性 emptyHint。
 * 行序在这里统一由 {@link orderLoginRows} 定稿（唯一的排序点）。
 */
export declare function buildLoginListingEvent(rows: LoginRow[], revision: number, filter: string): PresentationEvent;
/**
 * 中性降级：`ctx.authorization` 缺失（组合未启用该 seam）时的一行
 * `command_result`，不崩、不推 login_attempt（buildPermissionPickerEvent
 * 的「不可用回退 command_result」同款）。
 */
export declare function buildLoginUnavailableEvent(): PresentationEvent;
/**
 * `/login <provider>` 命中多个方式时的开层形态：把**宿主已命中的行**交给
 * Rust 作为初始可见集（`list.focusIds`），同时把 provider 词放进搜索框
 * （`list.filter`）作为可见的筛选上下文。
 *
 * 为什么不是只塞 filter：按名命中是「解码后的 provider/label 精确匹配」，
 * 而搜索是子串匹配——`openai` 会连带 `openai-codex` 的行，id 的编码字符
 * （如 `%20`）也可能让精确命中反被过滤掉。`focusIds` 是命中事实的单一
 * 语义：初始可见集与光标因此严格属于该 provider。用户一旦清空/编辑搜索，
 * focus 集即失效，回到常规子串搜索自然浏览完整行表。行表、行 id、
 * revision、emptyHint 全部原样保留，Enter 仍回传原行身份；非 listing 帧
 * （中性降级 command_result）原样返回。
 */
export declare function loginListingWithFocus(event: PresentationEvent, filter: string, rowIds: readonly string[]): PresentationEvent;
/**
 * 由稳定行 id 复原行的最小形态（`LoginBridge` 的 `resolveRow` 地基）：
 * 身份四元组经 `decodeLoginRowId` 可逆解码；`kind` 由身份推导 —— scope 为
 * 账号平台即 account 行、带 method 即 flow 行、同 scope 无 method 即
 * reference 行。`label` 取 provider 名（begin 管道只消费身份，label 仅为
 * 类型完备）。畸形 id → null，调用方按不可登处理。
 */
export declare function loginRowFromRowId(rowId: string): LoginRow | null;
/** 行的 seam 尝试键（账号行即 `deepseek-account-platform/default`；其余同式）。 */
export declare function loginRowFlowKey(row: LoginRow): string;
/**
 * DeepSeek 官方 key 通道的 settings 命名空间（`credential-ref` 叶子所在
 * ns）。与 `src/login-logout.ts` 的私有常量同值——该文件不在本片可改清单，
 * 唯一导出先落这里，后继片把登出侧收敛到本处。
 */
export declare const DEEPSEEK_OFFICIAL_NS = "llm-deepseek";
/**
 * 读一个 ns 的 `apiKeyEnv` 引用名（11 的读取路径；引用名解析的唯一实
 * 现）：`describe()` 条目的 `value.apiKeyEnv`（生效值，含 default 与用户
 * 覆写——用户改过则跟随用户的值）优先，缺失时回退该 ns schema `credential-ref`
 * 叶子的 `meta.default`（{@link schemaCredentialRefDefault}；恰好一个叶子
 * 才取，零/多不猜）。
 *
 * 本函数只回答「写到哪个 ref」；**行资格判定**（schema 的
 * credential-ref 叶子必须可证恰好一个，生效值在场也绕不过计数）在
 * {@link readOfficialKeyRef}——两者共用 descriptor 上的同一套读取。
 */
export declare function readNamespaceApiKeyRef(settings: LoginSettingsSeam | undefined, ns: string): string | undefined;
/**
 * 官方 key 通道的行资格与写入目标（唯一实现；
 * {@link readNamespaceApiKeyRef} 只回答「写到哪个 ref」，资格判定在这里）：
 *
 * - **计数核对（独立、无条件）**：该 ns schema 的 `credential-ref` 叶子必须
 *   可证**恰好一个**——不论 `value.apiKeyEnv` 是否有 raw 值、也不论有没有
 *   default（实测：双叶一 default 时官方默认展开会自动把生效值填成
 *   `'DEFAULT_REF'`，行曾因此带零诊断照常启用）。可证数量 ≠1 → 不合格
 *   （`leafCount` 点名实测数，停用诊断用它），且写入目标一并不给——歧义
 *   局面没有可证的「那个 ref」。
 * - **降级合同（schema 不可得 → 按**已取证的单叶合同放行**）**：describe 未
 *   携带 schema / ns 缺席 / 读失败时无法复核计数，此时只要生效值可解析就放
 *   行。理由：映射表登记时点核对过真实宿主 schema 为单叶；「不可观测」
 *   不等于「可证歧义」，而 describe 给出的生效值恰是宿主路由实际读取的绑定，
 *   跟随它不会写错目标；生效值也不在 → 照旧不合格（无引用事实可写）。该
 *   合同由测试钉死（tests/native-ref-guards.test.ts）——schema **在场**且
 *   可证多叶/零叶时必停用，不因 fixture 缺 schema 反推多叶可放行。
 */
export interface OfficialKeyRefRead {
    /** 行合格（计数可证恰好一个——或按单叶合同放行的 schema 不可得——且引用名可解析）。 */
    eligible: boolean;
    /** 实测叶子数（schema 可得时携带）；可证 ≠1 时停用诊断点名它。 */
    leafCount?: number;
    /** 写入目标（合格时才有；计数歧义/不可解析 → 缺席）。 */
    ref?: string;
    /** Explicit binding/default violates the host CredentialRef grammar. */
    refInvalid?: true;
}
export declare function readOfficialKeyRef(settings: LoginSettingsSeam | undefined, ns: string): OfficialKeyRefRead;
/**
 * `/login <provider>` 的按名解析（第二个词永按 provider 名解析、绝不当密钥
 * 值）：对 listing 帧的行做大小写不敏感匹配（identity 的 provider 段或行
 * label）。返回按序命中行。
 *
 * `foldMethods`（默认 true，`/logout` 的目标集合语义）把同
 * `(provider, source, refOrKey)` 的多方法折叠成一行——登出目标不随 method
 * 变化。`/login` 传 false：**同一 provider 的每个方式都是独立入口**，多个
 * 命中时调用方先开列表让用户选（交互：多方式先选择，不猜）。
 */
export declare function matchLoginRowsByProvider(event: PresentationEvent, word: string, options?: {
    foldMethods?: boolean;
}): LoginAttemptRow[];
