/**
 * dsh-build — Phase 2 runtime 快照 lane（status_snapshot 控制事件生产者）。
 *
 * 数据通道第二条 lane（执行合同 §2「Durable-derived current snapshot」）：
 * Session Log / 官方投影派生出的 current 值，作为 `status_snapshot` 控制事件
 * 推给 Rust 状态行（seq=0xffffffff, control=true，永不进入 durable seq）。
 *
 * 当前快照只填（契约「 主会话固定契约」的 status_snapshot 形状）：
 * - workdir / sessionId：SessionHeader（cwd / id）；
 * - gitBranch / worktree / gitDirty：GitInfoCache（异步缓存，缺失即隐藏）；
 * model / provider / reasoningEffort：live current 状态（
 *   实时 currentSelection，非 bootstrap 快照）；
 * permissionSandbox：live 生效权限；sessionName：live 会话标题
 *   （sessionTitle.get）；
 * - contextPct / contextUsed / contextMax：`contextPressure` 官方投影
 *   （projectedTokens / contextWindow，分母缺失时整项隐藏）；
 * - contextSystemTokens / contextToolsTokens / contextMessageTokens：
 *   `contextBreakdown` 官方投影（heuristic 组成近似，不等于 projectedTokens）；
 * - turns / steps / llmTimeMs / toolTimeMs / avgTTFT / tokPerSec：
 *   `sessionStats` 官方投影（turns/steps 累计计数；llmMs/toolMs 累计墙钟；
 *   avgTTFT = ttftMs / ttftSteps；tokPerSec = decodeTokens / decodeMs，取自
 *   底座的 decode 统计而非另算输出）；
 * - inputTokens / outputTokens / cacheReadTokens / cacheWriteTokens /
 *   cacheHitPct：`tokenUsage` 官方投影（input = uncachedInputTokens 官方桶名；
 *   cacheHitPct = cacheRead / (uncachedInput + cacheRead + cacheWrite)，输入侧
 *   分母、不含 output；仅精确 100% 才显示 100，接近 100% 的整数显示为 99）。
 *   provider 缓存字段可选，官方 wire 会把缺省强制成 0；`usageCacheProvenance`
 *   按同一替换/重试口径，用**已持有的重放数组**种子 + `session/event` 增量
 *   维护逐字段缺报计数（refresh 不读日志）；切换/回滚的 inputStopped 冻结
 *   窗口内 durable 事件仍按事件自身会话折入（输入冻结不是投影停止，投屏由
 *   条目窗口门决定），restore 不读日志。某字段有任一样本缺报即该字段缺省
 *   = 未知，绝不假报 0；另一字段仍可独立上报。
 * - 路由/窗口 fallback：生产宿主优先读 `session.requestHeader()` /
 *   `session.requestContext()` 的增量缓存折（O(1)）；`snapshotEvents()` 只在
 *   旧/测试 duck 面缺方法时回退，1s tick 不扫描真实会话日志。
 * - turnElapsedMs：turn/start 的 durable `event.time` → 本地单调时钟差值，
 *   turn/end 清空（仅运行时出现；resume 的历史 orphan turn/start 不计）；
 * - runningTasks：`ctx.jobs.list()`（non-consuming）非终态 job 数
 *   （0.1.7-rc.2 起按 caller 的 SessionId 过滤）。
 *
 * 所有字段缺来源即隐藏（缺失 = 数据不可用），状态行直接隐藏该项。
 *
 * 推送节奏：session/event（exact-agent 过滤后 onEvent）+ 1s 定时器 refresh；
 * 与上次 JSON 相同则跳过（revision 只在真实变化时递增）；tuiReady 前不推
 * （canPush 门控，避免把被丢弃的推送写进去重状态）。
 */
import { RESYNC_CONTROL_SEQ } from '../types.js';
import type { NotificationStatus, PresentationEvent } from '../types.js';
import { currentProjection, type ProjectionRead } from './projection-read.js';
import type { GitInfoSnapshot } from './git-info.js';
import { permissionPresetDisplayName } from '../commands.js';
import { UsageCacheProvenanceTracker } from './usage-provenance.js';
import type { UsageCacheCoverage } from './usage-provenance.js';
import { openDurableTurnStartSeq } from './resume-guard.js';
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
  header: { id: string; cwd?: string };
  /** 完整会话日志快照（旧/测试 duck 面的 durable fallback；不是 refresh 的常规来源）。 */
  snapshotEvents(): readonly SessionEventLike[];
  /** 宿主缓存的最新 request header 折（生产 refresh 的 O(1) 路由来源）。 */
  requestHeader?(): { config?: { provider?: string; model?: string; reasoningEffort?: string } } | undefined;
  /** 宿主缓存的最新 route metadata 折（生产 refresh 的 O(1) 窗口来源）。 */
  requestContext?(): { contextWindow?: number } | undefined;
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
  permission: () => { preset: string; sandbox?: string; name?: string } | null;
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

function isRecord(value: unknown): value is Record<string, unknown> {
  return value !== null && typeof value === 'object' && !Array.isArray(value);
}

const STATUS_PROJECTION_KEYS = ['sessionStats', 'tokenUsage', 'contextPressure', 'contextBreakdown'] as const;

function statusProjectionReader(session: SessionLike | null, projections: ProjectionsLike | null) {
  if (session === null || projections === null) return () => null;
  let readCut: (key: string) => ReturnType<ProjectionsLike['getProjections']>;
  try {
    const cut = projections.getProjections(session, STATUS_PROJECTION_KEYS);
    readCut = () => cut;
  } catch {
    // A throwing view can prevent the whole batch from returning a cut.
    readCut = key => projections.getProjections(session, [key]);
  }
  return (key: typeof STATUS_PROJECTION_KEYS[number]) => {
    try {
      const value = currentProjection(readCut(key), key);
      return isRecord(value) ? value : null;
    } catch {
      return null;
    }
  };
}

function isFiniteNumber(value: unknown): value is number {
  return typeof value === 'number' && Number.isFinite(value);
}

/**
 * Integer percentage for a 0..1 ratio. A non-full ratio must not read as an
 * exact 100% just because it rounds up: only the exact full value publishes
 * 100, otherwise 99 is the honest visible ceiling. Ratios above 1 (context
 * over capacity) keep their overflow rather than being clamped to full.
 */
function roundedPercent(ratio: number): number {
  const rounded = Math.round(ratio * 100);
  return ratio < 1 && rounded >= 100 ? 99 : rounded;
}

/** Validate one `request/header` config object (event data or cached fold). */
function headerConfigOf(
  config: unknown,
): { provider?: string; model?: string; reasoningEffort?: string } | undefined {
  if (!isRecord(config)) return undefined;
  const result: { provider?: string; model?: string; reasoningEffort?: string } = {};
  if (typeof config.provider === 'string' && config.provider.length > 0) result.provider = config.provider;
  if (typeof config.model === 'string' && config.model.length > 0) result.model = config.model;
  if (typeof config.reasoningEffort === 'string' && config.reasoningEffort.length > 0) {
    result.reasoningEffort = config.reasoningEffort;
  }
  // 只要找到一份合法的 config 就返回（即使字段缺失）：调用方逐字段判空，
  // 缺失即隐藏，不显示过期 bootstrap 值。
  return result;
}

/**
 * 从会话日志的 LATEST `request/header` 事件解析 config（旧/测试 duck 面）。
 * 三个 reason（initial / resume / change）都是合法来源——合同只问「最新一份
 * header 的 config」，不区分 reason（reason 是日志侧的审计语义，不影响当前
 * 值）。malformed 事件（非对象 data / 非对象 header / 非对象 config）安全
 * 忽略；取不到时返回 undefined（调用方隐藏该项，绝不显示过期 bootstrap 值）。
 */
export function latestRequestHeaderConfig(
  events: readonly SessionEventLike[] | undefined,
): { provider?: string; model?: string; reasoningEffort?: string } | undefined {
  if (events === undefined) return undefined;
  for (let index = events.length - 1; index >= 0; index -= 1) {
    const event = events[index];
    if (event?.type !== 'request/header') continue;
    const data = event.data as unknown as Record<string, unknown> | null;
    if (data === null || typeof data !== 'object' || Array.isArray(data)) continue;
    const header = data.header;
    if (!isRecord(header)) continue;
    const result = headerConfigOf(header.config);
    if (result !== undefined) return result;
  }
  return undefined;
}

/**
 * 生产 refresh 的路由 fallback：优先读宿主 `session.requestHeader()` 的
 * 增量缓存折（O(1)），只有旧/测试 duck 面没有该方法时才回退到一次性日志折。
 * 缓存折抛错视为不可用（隐藏该项），绝不在每个 1s tick 上重试全量扫描。
 */
function requestHeaderConfigOf(
  session: SessionLike | null,
): { provider?: string; model?: string; reasoningEffort?: string } | undefined {
  if (session === null) return undefined;
  if (typeof session.requestHeader !== 'function') {
    return latestRequestHeaderConfig(session.snapshotEvents());
  }
  try {
    return headerConfigOf(session.requestHeader()?.config);
  } catch {
    return undefined;
  }
}

/** Validate one route metadata object's positive contextWindow. */
function contextWindowOf(value: unknown): number | undefined {
  if (!isRecord(value)) return undefined;
  const contextWindow = value.contextWindow;
  return isFiniteNumber(contextWindow) && contextWindow > 0 ? contextWindow : undefined;
}

/**
 * 从会话日志的 LATEST `request/context` 事件解析 contextWindow（旧/测试面）。
 * `request/context` 数据直接是 `{ provider, model, contextWindow? }`（非
 * `data.header` 嵌套）；malformed 事件安全忽略。contextWindow 必须为正数
 * 才作为分母（非正数视为缺失）。
 */
export function latestRequestContextWindow(
  events: readonly SessionEventLike[] | undefined,
): number | undefined {
  if (events === undefined) return undefined;
  for (let index = events.length - 1; index >= 0; index -= 1) {
    const event = events[index];
    if (event?.type !== 'request/context') continue;
    const contextWindow = contextWindowOf(event.data);
    if (contextWindow !== undefined) return contextWindow;
  }
  return undefined;
}

/**
 * 生产 refresh 的窗口 fallback：优先读宿主 `session.requestContext()` 的增量
 * 缓存折（O(1)），只有旧/测试 duck 面没有该方法时才回退到一次性日志折。
 *
 * 契约差异（有意）：缓存折是 last-wins —— 最新 route metadata 没带
 * contextWindow 时该项隐藏，不再像旧日志扫描那样向更早事件借一个旧路由的
 * 容量。旧扫描会把过期容量和当前压力配对，官方 token-meter 也按最新
 * request/context 的缺失即无窗口处理；字段协议不变。
 */
function requestContextWindowOf(session: SessionLike | null): number | undefined {
  if (session === null) return undefined;
  if (typeof session.requestContext !== 'function') {
    return latestRequestContextWindow(session.snapshotEvents());
  }
  try {
    return contextWindowOf(session.requestContext());
  } catch {
    return undefined;
  }
}

/** 非终态 job 状态（运行中 / 停止中），其余一律不计。 */
export const RUNNING_JOB_STATUSES = new Set(['running', 'stopping']);

/**
 * runtime 快照构建器：revision 单调、asOfSeq 水位、values 缺值即隐藏。
 * 每帧不执行 git（依赖 GitInfoCache 的 >=5s 缓存）；失败全部降级为缺值。
 */
export class RuntimeSnapshotBuilder {
  private revision = 0;
  private lastJson: string | null = null;
  private activeTurnStart: number | null = null;
  private disposed = false;
  /** provider 缓存字段的 provenance：重放种子 + live 事件增量，refresh 零扫描。 */
  private readonly usageCacheProvenance = new UsageCacheProvenanceTracker();
  /**
   * Binding epoch. A refresh may await the git cache; if the session is rebound
   * (or a new enterChat starts) while it is in flight, the half-built frame
   * belongs to the previous binding and must not be pushed into the new one.
   */
  private bindEpoch = 0;
  /** 本地单调时钟的 epoch 锚点（构造时校准，抵御系统时钟跳变）。 */
  private readonly epochAnchor = Date.now() - performance.now();
  /**
   * Refresh request sequence. `refresh()` can overlap (event-driven + 1s
   * timer), and both await git/otherSessions, so completion order is not
   * start order. Only the newest request in the current binding may push:
   * an older cut that finishes later is stale by construction and would
   * otherwise raise `revision` over a newer frame.
   */
  private refreshSeq = 0;

  constructor(
    private readonly deps: RuntimeSnapshotDeps,
    private readonly onPush: (event: PresentationEvent) => void,
  ) {}

  /**
   * 用本条目已持有的重放数组重置缓存 provenance：enterChat 首绑/重绑与既有
   * resync 共用该入口。调用方传入已经拿到的日志数组，本方法不读日志。
   */
  seedUsageCacheProvenance(session: SessionLike, events: readonly SessionEventLike[]): void {
    if (this.disposed) return;
    this.usageCacheProvenance.seed(session, events);
  }

  /**
   * 喂入一条已过滤（exact-agent）的 live 会话事件：跟踪 turn 边界、增量折
   * 缓存 provenance，并触发一次 refresh。`session` 缺省取当前窗口（测试/旧
   * 调用面）；lifecycle 传入事件自身会话，后台条目也不会用错身份。输入冻结
   * 期间的 durable 事件同样走本入口（窗口门只管投屏，不管入账）。
   * malformed 事件（null/非对象/非数字 time）安全忽略。返回 refresh 的
   * promise（调用方可等待；wiring 层可忽略）。
   */
  onEvent(event: SessionEventLike, session?: SessionLike | null): Promise<void> {
    if (this.disposed) return Promise.resolve();
    const owner = session === undefined ? this.deps.session() : session;
    if (owner !== null) this.usageCacheProvenance.applyEvent(owner, event);
    const type = (event as { type?: unknown } | null)?.type;
    const time = (event as { time?: unknown } | null)?.time;
    if (type === 'turn/start') {
      // A malformed/missing start time is not a previous turn's time: drop the
      // elapsed value instead of continuing to report the old turn.
      this.activeTurnStart =
        typeof time === 'number' && Number.isFinite(time) && time > 0 ? time : null;
    } else if (type === 'turn/end') {
      this.activeTurnStart = null;
    }
    return this.refresh();
  }

  /**
   * Cancel any in-flight refresh before a new bind starts. The builder's turn
   * state and dedupe are reseeded by `resetForBind` once the replay is known.
   */
  invalidatePending(): void {
    this.bindEpoch += 1;
  }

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
  resetForBind(
    replayEvents: readonly SessionEventLike[],
    loadWatermark: number,
  ): void {
    this.bindEpoch += 1;
    this.activeTurnStart = null;
    const openSeq = openDurableTurnStartSeq(replayEvents);
    if (openSeq !== null && openSeq >= (Number.isFinite(loadWatermark) ? loadWatermark : 0)) {
      const openEvent = replayEvents.find((event) => event.seq === openSeq);
      const time = openEvent?.time;
      if (typeof time === 'number' && Number.isFinite(time) && time > 0) {
        this.activeTurnStart = time;
      }
    }
    // A rebind is a new projection owner even when every value is identical:
    // the transport cleared the old snapshot, so the next refresh must send.
    this.lastJson = null;
  }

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
  async refresh(): Promise<void> {
    if (this.disposed) return;
    if (!this.deps.canPush()) return;
    const epoch = this.bindEpoch;
    const seq = ++this.refreshSeq;
    try {
      const values = await this.buildValues();
      if (this.deps.forkAllowed) values.forkAllowed = this.deps.forkAllowed();
      // await 后、推送前复核所有权 —— buildValues 经 git
      // 缓存异步（不在一个事件循环内），dispose（重绑/卸载）落在此窗口
      // 时，旧 builder 不得再向 Rust 推送（dispose 后严格零推送）。同一窗口
      // 里的 rebind（bindEpoch 变化）同样丢弃半成品帧，避免旧绑定/旧会话
      // 的 values 在新 session_reset 之后落地。
      if (this.disposed || this.bindEpoch !== epoch) return;
      // 同一绑定内后到的 refresh 已接管：这帧即使值更新也更旧，丢弃。
      if (seq !== this.refreshSeq) return;
      const session = this.deps.session();
      const asOfSeq = session !== null ? Math.max(-1, session.seq - 1) : -1;
      // 去重只看 asOfSeq + values（revision 不在比较键里 —— 它随变化才递增）。
      const json = JSON.stringify({ asOfSeq, values });
      if (json === this.lastJson) return;
      const revision = this.revision + 1;
      const payload: StatusSnapshotPayload = { revision, asOfSeq, values };
      this.onPush({ seq: RESYNC_CONTROL_SEQ, kind: 'status_snapshot', payload, control: true });
      // Push succeeded: only now is this frame the dedupe baseline.
      this.lastJson = json;
      this.revision = revision;
    } catch {
      // 快照构建/推送失败：本次不提交去重状态（下个 tick 重试），不刷日志。
    }
  }

  /** 释放引用；之后不再推送、不再跟踪 turn。 */
  dispose(): void {
    this.disposed = true;
    this.activeTurnStart = null;
    this.lastJson = null;
  }

  /** 本地单调时钟的当前 epoch 估值（毫秒）。 */
  private nowMs(): number {
    return this.epochAnchor + performance.now();
  }

  /** 当前缓存 provenance 的常数时间读数；未种子/序号断裂 → 未知。 */
  private cacheUsageCoverage(): UsageCacheCoverage {
    return this.usageCacheProvenance.coverage();
  }

  private async buildValues(): Promise<StatusSnapshotValues> {
    const values: StatusSnapshotValues = { ...this.deps.accountBalance?.() };
    // locale 先行 —— 语言切换即便会话数据全缺也即时推送。
    values.locale = this.deps.locale();
    const session = this.deps.session();

    if (session !== null) {
      values.sessionId = session.header.id;
      if (typeof session.header.cwd === 'string' && session.header.cwd.length > 0) {
        values.workdir = session.header.cwd;
      }
    }

    // 路由是三字段一体的：live selection 存在即整体采信，effort 缺失就是该
    // 路由真的没有 reasoning 等级，绝不从日志里上一路由的
    // `request/header` 逐字段补齐 —— 否则切换路由后会显示上一模型的
    // `(off)`，直到下一次真实请求改写 header。只有完全没有 live selection
    // 时才整体回退到最新 header 的 config（reason initial/resume/change 均
    // 合法来源）；仍取不到 → 隐藏该项，不显示过期 bootstrap 值。
    const currentSelection = this.deps.currentSelection();
    if (currentSelection !== null) {
      if (typeof currentSelection.provider === 'string') values.provider = currentSelection.provider;
      if (typeof currentSelection.model === 'string') values.model = currentSelection.model;
      if (typeof currentSelection.reasoningEffort === 'string' && currentSelection.reasoningEffort.length > 0) {
        values.reasoningEffort = currentSelection.reasoningEffort;
      }
    } else {
      const headerConfig = requestHeaderConfigOf(session);
      if (headerConfig?.provider !== undefined) values.provider = headerConfig.provider;
      if (headerConfig?.model !== undefined) values.model = headerConfig.model;
      if (headerConfig?.reasoningEffort !== undefined) values.reasoningEffort = headerConfig.reasoningEffort;
    }

    // `preset` 有值即出徽标（custom 派生值不再因
    // resolve 抛错而整段消失）；`permissionSandbox` 仅在沙箱现读成功时并存；
    // 官方 optionOf 名透传（未映射第三方贡献预设与列表面一致）。
    const permission = this.deps.permission();
    if (permission !== null) {
      if (typeof permission.sandbox === 'string') {
        values.permissionSandbox = permission.sandbox;
      }
      // 徽标值与 locale 同帧折出（语言切换与权限切换都即时换语/换值）。
      // deps.locale 即 uiLocale()（单一事实源），显示名走同一映射点。
      values.permission = permissionPresetDisplayName(permission.preset, permission.name ?? '');
    }
    const sessionName = this.deps.sessionName();
    if (sessionName !== null) values.sessionName = sessionName;

    try {
      const git = await this.deps.git.get(session?.header.cwd);
      if (git !== null) {
        values.gitBranch = git.gitBranch;
        values.worktree = git.worktree;
        values.gitDirty = git.gitDirty;
      }
    } catch {
      // git 读取失败 → 隐藏（不刷日志）。
    }

    // 官方投影（sessionStats / tokenUsage / contextPressure / breakdown）
    const read = statusProjectionReader(session, this.deps.projections);
    const stats = read('sessionStats');
    const usage = read('tokenUsage');
    const pressure = read('contextPressure');
    const breakdown = read('contextBreakdown');
    Object.assign(values, this.deps.planGoal?.());
    if (stats !== null) {
      if (isFiniteNumber(stats.turns)) values.turns = stats.turns;
      if (isFiniteNumber(stats.steps)) values.steps = stats.steps;
      // 累计墙钟：llmMs / toolMs 是整段 durable log 的和；UI 以毫秒整数
      // 格式化。avgTTFT 必须除以携带首 token 的 step 数（0 分母隐藏）；
      // tokPerSec 只取底座 decode 统计（首 token → 组装消息且上报 output
      // 的 step），不是另行按总输出/总时长估算。
      if (isFiniteNumber(stats.llmMs)) values.llmTimeMs = Math.round(stats.llmMs);
      if (isFiniteNumber(stats.toolMs)) values.toolTimeMs = Math.round(stats.toolMs);
      if (isFiniteNumber(stats.ttftMs) && isFiniteNumber(stats.ttftSteps) && stats.ttftSteps > 0) {
        const average = stats.ttftMs / stats.ttftSteps;
        if (Number.isFinite(average)) values.avgTTFT = Math.round(average);
      }
      if (isFiniteNumber(stats.decodeMs) && isFiniteNumber(stats.decodeTokens) && stats.decodeMs > 0) {
        const perSecond = stats.decodeTokens / (stats.decodeMs / 1000);
        if (Number.isFinite(perSecond)) values.tokPerSec = Math.round(perSecond);
      }
    }
    if (usage !== null) {
      const uncached = usage.uncachedInputTokens;
      const output = usage.outputTokens;
      const cacheRead = usage.cacheReadTokens;
      const cacheWrite = usage.cacheWriteTokens;
      if (isFiniteNumber(uncached)) values.inputTokens = uncached;
      if (isFiniteNumber(output)) values.outputTokens = output;
      // 官方 wire 对缺省的 provider 缓存字段填 0；只有 provenance 证明每个
      // 已计入样本都上报了该字段时，累计值才是真实读数（显式 0 合法）。
      const coverage = this.cacheUsageCoverage();
      if (coverage.cacheRead && isFiniteNumber(cacheRead)) values.cacheReadTokens = cacheRead;
      if (coverage.cacheWrite && isFiniteNumber(cacheWrite)) values.cacheWriteTokens = cacheWrite;
      if (
        isFiniteNumber(uncached) &&
        coverage.cacheRead &&
        coverage.cacheWrite &&
        isFiniteNumber(cacheRead) &&
        isFiniteNumber(cacheWrite)
      ) {
        // 输入侧缓存比例：分母是全部输入桶（未缓存 + 读 + 写），不含 output。
        const inputSide = uncached + cacheRead + cacheWrite;
        if (inputSide > 0) values.cacheHitPct = roundedPercent(cacheRead / inputSide);
      }
    }
    if (breakdown !== null) {
      // heuristic 组成（近似值，三项之和不等于 projectedTokens）。缺 field 即
      // 隐藏该项；显式 0 是真实「没有该组成」，照常上报。
      if (isFiniteNumber(breakdown.systemTokens)) values.contextSystemTokens = breakdown.systemTokens;
      if (isFiniteNumber(breakdown.toolsTokens)) values.contextToolsTokens = breakdown.toolsTokens;
      if (isFiniteNumber(breakdown.messageTokens)) values.contextMessageTokens = breakdown.messageTokens;
    }
    if (pressure !== null) {
      const projected = pressure.projectedTokens;
      const contextWindow = pressure.contextWindow;
      // 分母缺失（contextWindow 无）→ 整项隐藏（Reference 08 §3）。
      // 官方 `contextPressure.contextWindow` 缺失时，分母回退到日志最新
      // `request/context.contextWindow`（durable fallback）；仍取不到 → 隐藏。
      if (isFiniteNumber(projected) && isFiniteNumber(contextWindow) && contextWindow > 0) {
        values.contextUsed = projected;
        values.contextMax = contextWindow;
        values.contextPct = roundedPercent(projected / contextWindow);
      } else if (isFiniteNumber(projected)) {
        const fallbackWindow = requestContextWindowOf(session);
        if (fallbackWindow !== undefined && fallbackWindow > 0) {
          values.contextUsed = projected;
          values.contextMax = fallbackWindow;
          values.contextPct = roundedPercent(projected / fallbackWindow);
        }
      }
    }

    // 当前 turn elapsed（仅运行时；turn/start durable time → 单调 now）
    if (this.activeTurnStart !== null) {
      const elapsed = this.nowMs() - this.activeTurnStart;
      if (elapsed >= 0) values.turnElapsedMs = Math.round(elapsed);
    }

    if (this.deps.jobs !== null) {
      try {
        const caller = this.deps.caller?.();
        const running = this.deps.jobs
          .list(caller)
          .filter((job) => RUNNING_JOB_STATUSES.has(job.status ?? '')).length;
        values.runningTasks = running;
      } catch {
        // jobs 读不了 → 隐藏。
      }
    }

    // 仅在 Orca 能处理 Stop 时关闭终端完成提醒。
    const active = await this.deps.orcaHooksActive?.();
    if (active !== undefined) values.orcaHooksActive = active;

    // 唯一计算的第二消费者（picker 载荷是第一个）；全空/无活性 → 整段省略
    // （同 runningTasks 仅 >0 出现的口径），读失败 → 隐藏（不刷日志）。
    if (this.deps.otherSessions !== undefined) {
      try {
        const others = await this.deps.otherSessions();
        if (others.some((o) => o.running === true || o.waiting === true)) {
          values.otherSessions = others;
        }
      } catch {
        // otherSessions 读不了 → 隐藏。
      }
    }

    return values;
  }
}
