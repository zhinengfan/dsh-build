import type { NotificationStatus, PresentationEvent } from '../types.js';
import { type ProjectionRead } from './projection-read.js';
import type { GitInfoSnapshot } from './git-info.js';
import type { GoalStatus, PlanStatus } from './plan-goal.js';
/** （切片份额）：其他活会话的实时状态（呈现 DTO —— 会话 id +
 * 状态布尔，零服务对象）。取数走唯一计算（session-startup
 * `liveSessionsStatusOf`：running = 宿主 `workspace/session-activity` 瀑布
 * 非空、waiting = 会话或侧聊有待处理项），与 resume picker 载荷的
 * `running`/`waiting` 字段同源（N 单一合同约束：一个计算、两个消费者，
 * 不建第二状态通道）。必须用 type alias（同 values 形状的
 * JsonValue 隐式索引签名约束）。 */
export type OtherSessionStatusSnapshot = {
    sessionId: string;
    running?: boolean;
    waiting?: boolean;
};
/** status_snapshot 的 values 形状（契约；缺失字段 = 数据不可用）。
 * 必须用 type alias（TS 隐式索引签名）才能直接赋给
 * `PresentationEvent.payload: JsonValue`。 */
export type StatusSnapshotValues = NotificationStatus & Partial<import('./account-balance.js').BalanceDisplay> & {
    /** 界面 locale（language 设置的解析结果；TS 单一事实源，Rust 只消费）。 */
    locale?: 'zh' | 'en';
    forkAllowed?: boolean;
    workdir?: string;
    gitBranch?: string;
    worktree?: string;
    gitDirty?: boolean;
    model?: string;
    provider?: string;
    reasoningEffort?: string;
    permissionSandbox?: string;
    /** composer 常驻权限徽标值 —— `current(session)` 全值域
     * （preset key / `auto` / `custom`）按快照 locale 本地化（zh 走键表、含
     * `auto` 独立文案；en 回退原始键）。与 permissionSandbox（沙箱原值，状态
     * 行 registry 项）并存；composer 信息行渲染本字段，catalog-changed 随快照
     * 即时刷新。 */
    permission?: string;
    sessionName?: string;
    sessionId?: string;
    contextPct?: number;
    contextUsed?: number;
    contextMax?: number;
    /** `contextBreakdown` heuristic 组成（近似，三项之和不等于 projectedTokens）。 */
    contextSystemTokens?: number;
    contextToolsTokens?: number;
    contextMessageTokens?: number;
    /** 输入侧缓存比例：cacheRead / (uncachedInput + cacheRead + cacheWrite)。 */
    cacheHitPct?: number;
    /** 累计缓存读写；仅在每个已计入的 provider usage 样本都上报该字段时出现
     * （官方投影会把缺省字段强制成 0，不能当作真实零值）。 */
    cacheReadTokens?: number;
    cacheWriteTokens?: number;
    turnElapsedMs?: number;
    runningTasks?: number;
    turns?: number;
    steps?: number;
    inputTokens?: number;
    outputTokens?: number;
    tokPerSec?: number;
    avgTTFT?: number;
    llmTimeMs?: number;
    toolTimeMs?: number;
    /** 其他活会话状态段（状态行提示）—— 全空/无活性时整段省略。 */
    otherSessions?: OtherSessionStatusSnapshot[];
    plan?: PlanStatus;
    goal?: GoalStatus;
};
/** `status_snapshot` 控制事件载荷（revision 单调 + asOfSeq 水位 + values）。 */
export type StatusSnapshotPayload = {
    revision: number;
    asOfSeq: number;
    values: StatusSnapshotValues;
};
/** `Session` 的 duck-typed 读面（只消费 header.cwd / header.id / seq /
 * snapshotEvents()）。`Session.events` 自 0.1.2-alpha.4 起移除（0.1.2-rc.1 已不在
 * 类声明上）；公开只读面是 `snapshotEvents()`，durable fallback 一律从该快照折取。 */
export interface SessionLike {
    seq: number;
    header: {
        id: string;
        cwd?: string;
    };
    /** 完整会话日志快照（旧/测试 duck 面的 durable fallback；不是 refresh 的常规来源）。 */
    snapshotEvents(): readonly SessionEventLike[];
    /** 宿主缓存的最新 request header 折（生产 refresh 的 O(1) 路由来源）。 */
    requestHeader?(): {
        config?: {
            provider?: string;
            model?: string;
            reasoningEffort?: string;
        };
    } | undefined;
    /** 宿主缓存的最新 route metadata 折（生产 refresh 的 O(1) 窗口来源）。 */
    requestContext?(): {
        contextWindow?: number;
    } | undefined;
}
/**
 * SessionEvent 的 duck-typed 读面（消费 type / seq / time / data）。
 * data 为 unknown（durable fallback 解析 request/header 与 request/context
 * 时按需收窄）；旧 fixture 未携带 data 时安全忽略。seq 可选（测试合成的
 * 事件不带 seq；真实 durable 事件总有），用于缓存 provenance 的连续性门。
 */
export interface SessionEventLike {
    type: string;
    /**
     * Durable Session Log seq：缓存 provenance 的连续性门，也用于重放时判定
     * turn 是否本进程开启。可选（测试合成事件不带 seq；真实 durable 事件总有）。
     */
    seq?: number;
    time: number;
    data?: unknown;
}
/** 当前（live）模型选择。 */
export interface ModelSelection {
    provider: string;
    model: string;
    reasoningEffort?: string;
}
/** `ctx.sessionProjections` 的 duck-typed 读面（一致 cut 快照）。 */
export interface ProjectionsLike {
    getProjections(session: unknown, keys: readonly string[]): ProjectionRead<Record<string, unknown>>;
}
/** `ctx.jobs.list()` 返回的 JobView（0.1.7-rc.2 投影类型）的 duck-typed 面。 */
export interface JobViewLike {
    status?: string;
}
/** `ctx.jobs` 的 duck-typed 读面（只用 non-consuming list）。 */
export interface JobsLike {
    list(caller?: unknown): JobViewLike[];
}
/** GitInfoCache 的 duck-typed 读面。 */
export interface GitInfoCacheLike {
    get(cwd: string | undefined): Promise<GitInfoSnapshot | null>;
}
/** builder 依赖（全部由 wiring 层注入；getter 保持 session/model 实时）。 */
export interface RuntimeSnapshotDeps {
    /** 当前会话（enterChat 后非空）。 */
    session: () => SessionLike | null;
    forkAllowed?: () => boolean;
    /** 当前（live）模型选择。 */
    currentSelection: () => ModelSelection | null;
    /** live 生效权限（preset 名 + 解析后的 sandbox； 起 sandbox/name
     * 可缺省 —— custom 派生值无 spec，逐项降级）。 */
    permission: () => {
        preset: string;
        sandbox?: string;
        name?: string;
    } | null;
    /** live 会话标题（sessionTitle.get）。 */
    sessionName: () => string | null;
    /** `ctx.sessionProjections`（不可用为 null → 投影派生值全部隐藏）。 */
    projections: ProjectionsLike | null;
    /** `ctx.jobs`（不可用为 null → runningTasks 隐藏）。 */
    jobs: JobsLike | null;
    /** git 信息缓存（cwd 键控）。 */
    git: GitInfoCacheLike;
    /** `jobs.list` 的 caller（主会话的 SessionId；缺省 = 只看 unowned job）。 */
    caller?: () => unknown;
    /** 推送门控（tuiReady 前返回 false —— 不计算不去重，避免状态污染）。 */
    canPush: () => boolean;
    /** 当前界面 locale（language 设置解析结果；进 values.locale 推送）。 */
    locale: () => 'zh' | 'en';
    /** Suppress terminal completion alerts only while Orca can handle Stop. */
    orcaHooksActive?: () => Promise<boolean | undefined>;
    accountBalance?: () => import('./account-balance.js').BalanceDisplay | undefined;
    /** 其他活会话状态（状态行提示段数据源；缺省 = 段隐藏）。
     * 取数走唯一计算（liveSessionsStatusOf），每次 refresh 现问。 */
    otherSessions?: () => Promise<OtherSessionStatusSnapshot[]>;
    planGoal?: () => Pick<StatusSnapshotValues, 'plan' | 'goal'>;
}
/**
 * 从会话日志的 LATEST `request/header` 事件解析 config（旧/测试 duck 面）。
 * 三个 reason（initial / resume / change）都是合法来源——合同只问「最新一份
 * header 的 config」，不区分 reason（reason 是日志侧的审计语义，不影响当前
 * 值）。malformed 事件（非对象 data / 非对象 header / 非对象 config）安全
 * 忽略；取不到时返回 undefined（调用方隐藏该项，绝不显示过期 bootstrap 值）。
 */
export declare function latestRequestHeaderConfig(events: readonly SessionEventLike[] | undefined): {
    provider?: string;
    model?: string;
    reasoningEffort?: string;
} | undefined;
/**
 * 从会话日志的 LATEST `request/context` 事件解析 contextWindow（旧/测试面）。
 * `request/context` 数据直接是 `{ provider, model, contextWindow? }`（非
 * `data.header` 嵌套）；malformed 事件安全忽略。contextWindow 必须为正数
 * 才作为分母（非正数视为缺失）。
 */
export declare function latestRequestContextWindow(events: readonly SessionEventLike[] | undefined): number | undefined;
/** 非终态 job 状态（运行中 / 停止中），其余一律不计。 */
export declare const RUNNING_JOB_STATUSES: Set<string>;
/**
 * runtime 快照构建器：revision 单调、asOfSeq 水位、values 缺值即隐藏。
 * 每帧不执行 git（依赖 GitInfoCache 的 >=5s 缓存）；失败全部降级为缺值。
 */
export declare class RuntimeSnapshotBuilder {
    private readonly deps;
    private readonly onPush;
    private revision;
    private lastJson;
    private activeTurnStart;
    private disposed;
    /** provider 缓存字段的 provenance：重放种子 + live 事件增量，refresh 零扫描。 */
    private readonly usageCacheProvenance;
    /**
     * Binding epoch. A refresh may await the git cache; if the session is rebound
     * (or a new enterChat starts) while it is in flight, the half-built frame
     * belongs to the previous binding and must not be pushed into the new one.
     */
    private bindEpoch;
    /** 本地单调时钟的 epoch 锚点（构造时校准，抵御系统时钟跳变）。 */
    private readonly epochAnchor;
    /**
     * Refresh request sequence. `refresh()` can overlap (event-driven + 1s
     * timer), and both await git/otherSessions, so completion order is not
     * start order. Only the newest request in the current binding may push:
     * an older cut that finishes later is stale by construction and would
     * otherwise raise `revision` over a newer frame.
     */
    private refreshSeq;
    constructor(deps: RuntimeSnapshotDeps, onPush: (event: PresentationEvent) => void);
    /**
     * 用本条目已持有的重放数组重置缓存 provenance：enterChat 首绑/重绑与既有
     * resync 共用该入口。调用方传入已经拿到的日志数组，本方法不读日志。
     */
    seedUsageCacheProvenance(session: SessionLike, events: readonly SessionEventLike[]): void;
    /**
     * 喂入一条已过滤（exact-agent）的 live 会话事件：跟踪 turn 边界、增量折
     * 缓存 provenance，并触发一次 refresh。`session` 缺省取当前窗口（测试/旧
     * 调用面）；lifecycle 传入事件自身会话，后台条目也不会用错身份。输入冻结
     * 期间的 durable 事件同样走本入口（窗口门只管投屏，不管入账）。
     * malformed 事件（null/非对象/非数字 time）安全忽略。返回 refresh 的
     * promise（调用方可等待；wiring 层可忽略）。
     */
    onEvent(event: SessionEventLike, session?: SessionLike | null): Promise<void>;
    /**
     * Cancel any in-flight refresh before a new bind starts. The builder's turn
     * state and dedupe are reseeded by `resetForBind` once the replay is known.
     */
    invalidatePending(): void;
    /**
     * Rebind-time reset: derive the active turn from the authoritative replay and
     * force the next refresh to push even when the computed JSON is unchanged.
     *
     * Rust clears its `status_snapshot` on `session_reset`; a per-session builder
     * that kept running in the background may already have deduped the same
     * values, so without clearing `lastJson` the fresh binding would leave the
     * status line empty. `replayEvents` also replaces the live-only turn tracking
     * on a cold rebind: a turn that was already running when this process bound
     * the session (or when the user switched back) keeps its durable start time,
     * so the elapsed value is continuous. A durable open turn older than the
     * process load watermark is a cold-resume orphan, not live work, and is not
     * projected as running.
     *
     * Cache-field provenance is intentionally NOT reseeded here. The bind seeds
     * it from the same authoritative replay array immediately before this call,
     * and both run in one synchronous section (no await between them), so an
     * event cannot be appended in the gap. If an await is ever introduced
     * between the seed and this reset, reseed provenance from `replayEvents`
     * here (or move the seed after that await) instead of relying on call order.
     */
    resetForBind(replayEvents: readonly SessionEventLike[], loadWatermark: number): void;
    /**
     * 重建快照并按需推送（与上次 JSON 相同则跳过；revision 只在变化时递增）。
     * 任何依赖失败都收敛为缺值，绝不抛错。
     *
     * Ordering contract (same binding): the request sequence is taken when this
     * refresh starts, and only the newest request may publish. A cut that began
     * earlier but finishes later carries older values, so publishing it would
     * attach a higher revision to staler data and defeat Rust's `revision >=`
     * guard. `lastJson`/`revision` commit only after `onPush` returns: a
     * transient push failure must leave the frame eligible for the next tick
     * instead of deduping it forever.
     */
    refresh(): Promise<void>;
    /** 释放引用；之后不再推送、不再跟踪 turn。 */
    dispose(): void;
    /** 本地单调时钟的当前 epoch 估值（毫秒）。 */
    private nowMs;
    /** 当前缓存 provenance 的常数时间读数；未种子/序号断裂 → 未知。 */
    private cacheUsageCoverage;
    private buildValues;
}
