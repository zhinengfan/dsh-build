import type { ThemeSetting } from "../config/theme.js";
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { Session, SessionStore } from '@deepseek-ai/dsh-session';
import type { Agent, AgentHandle, ModelSelection } from '@deepseek-ai/dsh-agent';
import type { EventBatcher } from '../batcher.js';
import type { SubmitLane } from '../runtime/submit-lane.js';
import type { AgentTransitionCoordinator } from '../runtime/agent-transition.js';
import type { SubmissionQueueProjection } from '../runtime/submission-queue.js';
import type { BoundWindow, EntryAddress, NativeBinding, TuiAction } from '../types.js';
import type { JobOutputThrottleSetting, SessionStartupSetting, StartupModeSetting, ThinkingDefault } from '../config/schema.js';
import type { DisplayEffective } from '../config/display-catalog.js';
import type { LanguageSetting } from '../config/language.js';
import type { StatusItemId } from '../config/status-catalog.js';
import type { ConfigStore, ScopeId } from '../config/scopes.js';
import type { ThinkingSetting } from '../config/thinking-setting.js';
import type { ToolPresenter } from '../tools.js';
import type { ApprovalAnswerer } from '../approval.js';
import type { QuestionBridge } from '../questions.js';
import type { CommandBridge, ModelSwitchOutcome, ThinkingCommandOutcome } from '../commands.js';
import type { RuntimeSnapshotBuilder } from '../runtime/snapshot.js';
import type { MemberRuns } from './team-session.js';
import type { TeamMode } from './team-mode.js';
import type { WorkSurfaceBridge } from '../runtime/work-surfaces.js';
import type { ConsoleCapture } from './console-capture.js';
import type { ResumeSearch } from './resume-search.js';
import type { PersistedSessionRecord } from '../session-picker.js';

/**
 * Per-open `/resume` refresh watch: one 1s tick that performs a
 * cheap light projection (title/unread/running, no log reads) and compares the
 * host pin/archive getters — a change triggers the only full re-gather. Owned
 * here so close/apply/reset/teardown can stop it deterministically; the work
 * itself lives in `session-startup.ts`.
 */
export interface ResumePickerWatch {
  ctx: Context;
  logger: Logger;
  /** Host pin order + archive set stamp of the last observed frame. */
  lastStoreStamp: string | undefined;
  timer: ReturnType<typeof setInterval> | null;
  inFlight: boolean;
  /** A refresh requested while one was in flight; `full` supersedes `light`. */
  queued: 'full' | 'light' | null;
}

/** Process callbacks supplied by the composition root before chat entry. */
export interface RuntimeCallbacks {
  onAction(action: TuiAction): void;
  modelDirectSwitch(name: string, effort: string | undefined): Promise<ModelSwitchOutcome>;
  effortCommand(arg: string | undefined): Promise<ModelSwitchOutcome>;
  thinkingCommand(mode: 'on' | 'off' | undefined): Promise<ThinkingCommandOutcome>;
}

/** Successful opening only; resume_complete also settles rejected/failed requests. */
export interface OpenCommittedReceipt {
  status: 'committed';
  targetSessionId: string;
  generation: number;
  entry: 'startup' | 'resume' | 'new' | 'fork' | 'rewind';
}

/**
 * 活会话表条目 —— 一个保活会话的**唯一**载体（句柄 + 会话绑定 + 桥表）。切换不再拆源：切走 = 本条目的**观察面**卸下（queue watch /
 * visibility/adapters/catalog watch / work surfaces / @file query / 命令注册
 * —— 一切向当前屏幕投递的面），**存活面**（listener/stream watch/审批·提问·
 * 命令桥/快照定时器/batcher/折卷 projector/config store）随条目
 * 整体留驻，直到显式停止/归档或进程退出。`RuntimeState` 上
 * 不再有这些字段的扁平副本；`activeSessionId` 只是当前窗口的**选择器**。
 */
export interface LiveSessionEntry extends EntryAddress {
  readonly submissions: import('./submission-receipt.js').SubmissionLedger;
  session: Session;
  handle: AgentHandle;
  /**
   * 本会话模型选择**意图**代际：每次模型/effort 命令在入口或 apply 准入时
   * 自增。跨 await 的迟到结果必须在每个交付边界核对该值，旧意图不得覆盖
   * 新选择、推旧浮层/错误或保存旧默认。它只按会话归属，不随切换改变。
   */
  modelSelectionIntent: number;
  /** Last applied intent, to attribute delayed profile-save results. */
  modelSelectionAppliedIntent?: number;
  /** 冷恢复水位（本会话首次 bind 的 `session.seq`；重绑不重置——
   * 存活期间本进程开启的任何开放 tail 都按 live 算）。 */
  durableTurnLoadWatermark: number;
  /** 本绑定的 live 折卷状态（重放 = 整卷新折替换；listener/stream watch 每次现读）。 */
  projector: import('../projection.js').PresentationProjector | null;
  /**
   * True while `enterChat` is about to take the authoritative replay snapshot.
   * An already-installed listener must not project/live-deliver events during
   * that window: they are appended to the Session Log and therefore included
   * in the snapshot. After the snapshot there is no await before the
   * reset/replay delivery, so the flag returns to false immediately. Transport
   * ordering state only — the Session Log stays the single message authority.
   */
  rebindActive: boolean;
  batcher: EventBatcher | null;
  disposeListener: (() => boolean) | null;
  disposeStreamWatch: (() => boolean) | null;
  memberRuns?: MemberRuns;
  teamMode?: TeamMode;
  /** Local stop-request times survive a rebind, never a new agent instance. */
  jobStops?: Map<string, number>;
  disposeMemberRuns?: () => void;
  toolPresenter: ToolPresenter | null;
  approvalAnswerer: ApprovalAnswerer | null;
  disposeApproval: (() => void) | null;
  questionBridge: QuestionBridge | null;
  disposeQuestions: (() => void) | null;
  commandBridge: CommandBridge | null;
  disposeCommands: (() => void) | null;
  snapshotBuilder: RuntimeSnapshotBuilder | null;
  disposeSnapshotTimer: (() => void) | null;
  configStore: ConfigStore | null;
  recomputeConfigs: (() => void) | null;
  disposeQueueWatch: (() => void) | null;
  disposeVisibilityWatch: (() => void) | null;
  disposeAdaptersWatch: (() => boolean) | null;
  disposePermissionCatalogWatch: (() => boolean) | null;
  workSurfaces: WorkSurfaceBridge | null;
  fileReferenceQuery: { revision: number; controller: AbortController } | null;
}

/**
 * Durable outcome of the one ordered teardown. `ok` is true only when every
 * session known to the process was flushed through the public
 * `SessionStore.flush()` boundary and at least one durability listener
 * participated for each. The TUI quit funnel exits non-zero when this is not
 * ok; a flush failure is never reported as a clean exit.
 */
/** Public read handle used to prove the stored tail covers the live session. */
export interface SessionReadHandleLike {
  readonly header?: unknown;
  read(offset?: number, length?: number): Promise<{ events: readonly { seq?: number }[] }>;
  close(): Promise<void>;
}

/** Public durability service seam used by teardown to prove materialization. */
export interface SessionPersistenceLike {
  flush(): Promise<void>;
  open(id: string, access: 'read'): Promise<SessionReadHandleLike>;
  /** Optional public materialization metadata (JSONL supplies it). */
  stat?(id: string): Promise<{ formatStatus?: string; sizeBytes?: number } | undefined>;
  /**
   * The host's own corpus listing. A pure function of the physical files the
   * backend stats, which is what makes the `/resume` corpus snapshot's
   * identity proof sufficient to reuse a previous listing.
   */
  list?(): Promise<readonly PersistedSessionRecord[]>;
  /**
   * The backend's public construction config. The JSONL backend exposes its
   * `root` and `compression` here, which is how `/resume` reaches the physical
   * corpus without re-declaring where the host keeps its logs.
   */
  config?: { root?: string; compression?: string };
}

export interface TeardownResult {
  readonly ok: boolean;
  /** Stable, human-readable failure entries; also written to the diagnostic log. */
  readonly failures: readonly string[];
}

export interface RuntimeState {
  mcpDiagnostics?: import('./mcp-diagnostics.js').McpDiagnostics;
  // Composition, lifecycle, and host services
  presentEnabled?: boolean;
  /** Unset only before composition; retained through agent/session rebinds. */
  callbacks?: RuntimeCallbacks;
  disposed: boolean;
  /**
   * The single shared teardown run. Concurrent quit/fatal/unload callers await
   * this exact promise, so a second `requestQuit` can never resolve early and
   * exit with a different code while the first flush is still in flight.
   */
  teardownRun?: Promise<TeardownResult> | null;
  quitConfirmation?: { key: string; expires: number };
  exitRequested?: boolean;
  /** The one async bootstrap; teardown waits for it before coverage. */
  bootstrapRun?: Promise<void> | null;
  claimController?: AbortController;
  sessions: SessionStore | null;
  /** Host persistence service; absent only before composition or in fixtures. */
  sessionPersistence?: SessionPersistenceLike | null;
  /** Lazy lookup for a persistence service registered after the first capture. */
  persistenceLookup?: (() => SessionPersistenceLike | null) | null;
  /**
   * The single-owner session catalog (lazy; created on first use by the
   * startup claim and `/resume`). One catalog per runtime state shares the
   * corpus snapshot, the read identity proof and the summary cache between
   * startup and every panel open in this process.
   */
  sessionCatalog?: import('./session-catalog.js').SessionCatalog;

  // Terminal ownership and event delivery
  native: NativeBinding | null;
  /**
   * （终端所有权）：TUI 持屏期间的 JS console 写出口守卫。startTui 前
   * 装、终端归还（native.dispose）后释放；null/缺省 = 进程自己的 console
   * 照常写终端。宿主包仍会用 `console.error` 输出诊断（例如
   * `dsh-llm-deepseek-api-key` 的模型列目录行），持屏期间那会落在 composer
   * 行并残留。
   */
  consoleCapture?: ConsoleCapture | null;
  /** True once startTui succeeded (control events may only be pushed after). */
  tuiReady: boolean;
  resyncRequested: boolean;
  sideParent?: RuntimeState;
  sideChats?: import('./side-chat.js').SideChats;
  userTerminal?: import('./user-terminal.js').UserTerminalBridge;
  inlineShells?: Map<string, import('./inline-shell.js').ActiveInlineShell>;

  // Effective settings and picker revisions
  /** Phase 2 effective 显示配置（display_config 数据源）。 */
  displayEffective: DisplayEffective | null;
  /** effective Fullscreen turn-rail preference (same display_config snapshot). */
  showTimelineEffective?: boolean | null;
  /** Phase 2 effective 状态行条目（status_config 数据源）。 */
  statusEffective: Record<StatusItemId, boolean> | null;
  /** effective language 设置（system|zh|en；locale 推送数据源）。 */
  languageEffective: LanguageSetting | null;
  themeEffective?: ThemeSetting;
  /**
   * effective 启动模式（chat_start `startupScreenMode`
   * 数据源）。`remember` 的本进程记忆见 `lastScreenMode`。
   */
  startupModeEffective: StartupModeSetting | null;
  /**
   * 会话启动行为（claim|new）的 effective 值 —— bootstrap 在**创建任何 agent
   * 之前**解析（（三）），此后只用于 `/display` 面板
   * 回显。session 层不参与启动决策，面板回显包含本进程内存值以便用户看到
   * 自己刚做的选择（反馈文案明确「下次启动生效」）。
   */
  sessionStartupEffective: SessionStartupSetting | null;
  /**
   * 后台任务输出通知节流的 effective 值（off|1s|3s|10s）。WorkSurfaceBridge
   * 每次通知路径判定时现读（热提交即生效）；`off` 整体关闭通知。
   */
  jobOutputThrottleEffective: JobOutputThrottleSetting | null;
  /**
   * 本进程内最后一次显式模式切换（`remember` 语义的
   * 数据面；会话内存 —— 跨进程重启回落 fullscreen，偏差记录在案）。
   */
  lastScreenMode: 'fullscreen' | 'minimal' | null;
  /**
   * `/settings` 浮层的保存 scope（`s` 循环它；apply 携带）。与 `/display`
   * 的 scope 一样是面板状态，不是配置项。
   */
  settingsScope: ScopeId;
  /** `/settings` 的 revision 守卫（每次重推自增；过期 apply 被拒）。 */
  settingsRevision: number;
  presetAvailable?: boolean;
  /** model 与 model_detail 的 catalog revision（旧 apply 拒绝）。 */
  modelCatalogRevision: number;
  /**
   * 权限目录代际 —— 每次
   * `buildPermissionPickerEvent` 构建自增并随载荷 `revision` 下发（picker 与
   * 环共用），`permission-presets/catalog-changed` 经环重推推进。Rust 危险
   * 确认门据此判「确认面落后于最新目录」。
   */
  permissionCatalogRevision: number;

  // User thinking preference and its window projection
  /**
   * 用户级 thinking 默认态（`/thinking on|off`）：`auto` = 无持久用户值，
   * 保持既有产品行为；只读 user 层，不折 project/session 旧覆盖。
   */
  thinkingDefault: ThinkingDefault;
  /**
   * 只在一次成功的 `/thinking on|off` 后前进。`display_config` 携带它；Rust
   * 只在 revision 前进或 default 真正变化时重套已有节点，普通设置保存/宿主
   * 通知的同值快照不会清除用户手动折叠。
   */
  thinkingRevision: number;
  /**
   * Process-level owner of the user-only `/thinking` setting: committed
   * default, revision, single-write token and event-driven reconciliation.
   * It belongs to the user setting (not a session window), so a write that
   * crosses a session switch/exit is still owned by one token; `thinkingDefault`
   * / `thinkingRevision` above are only the current-window projection mirrors.
   */
  thinkingSetting: ThinkingSetting | null;

  // Resume picker lifetime and search
  /**
   * `/resume` 面板的 revision（每次重推自增）。搜索结果必须与当前 revision
   * 同源；旧 revision 的结果直接丢弃（面板已换内容）。
   */
  resumePickerRevision: number;
  /** One list read, cancellable even before the first snapshot exists. */
  resumeFrameRead?: AbortController;
  /**
   * `/resume` 面板的**帧新鲜度**令牌（每次推送自增，后台刷新也推进）。
   * 与 `resumePickerRevision`（动作/搜索令牌）分开：后台刷新不推进动作令牌，
   * 否则刷新生效期间用户动作会被判成 stale；Rust 用本令牌拒绝迟到旧帧。
   */
  resumePickerFrameRevision: number;
  /** `/resume` 打开寿命的后台刷新定时器（关闭/提交/重置时停止）。 */
  resumePickerWatch: ResumePickerWatch | null;
  resumeSearch: {
    queryRevision: number;
    scopeRevision: number;
    sourceFrameRevision: number;
    resultFrameRevision: number;
    controller: AbortController;
    search?: ResumeSearch;
  } | null;

  // Live sessions, window transitions, and input ownership
  /**
   * 活会话表 —— 切走不再拆源，每个保活会话的句柄+绑定+桥表
   * 整组活在这里（单活动_观察_，多活动_句柄_；条目结构见
   * {@link LiveSessionEntry}）。可选字段：`index.ts` 组合根与既有测试夹具未
   * 列时按惰性初始化处理（`liveTableOf`，同 `projectionFor` 的 house 先例）。
   * 无淘汰（N 合同原文「活到显式停止/归档或进程退出」；内存驻留单调增长是
   * 已登记的关注项，N Risks 1）。
   */
  liveSessions?: Map<string, LiveSessionEntry>;
  /**
   * 按会话投递水位表 —— durable 前沿按会话 id 记账（原
   * `lastSeq` 单字段的全局单值由此取代为「每会话一条」）。读写走本模块的
   * `sessionWatermark` / `advanceSessionWatermark` / `clearSessionWatermark`
   * （惰性建账 + 幂等清账；清账点 = 切换 dispose 路径）。可选字段：
   * `index.ts` 组合根与既有测试夹具未列时按惰性初始化处理。
   */
  sessionWatermarks?: Map<string, number>;
  /**
   * 当前观察窗口的选择器（**只**用于同步 active-window 查找）。null = 窗口
   * 悬空（启动 picker / 切换 disposer 窗口 / 退出）。它不锁步任何 per-session
   * 资源：会话、句柄、模型 ref 与全部桥都由 `liveSessions` 的条目唯一持有。
   * 异步回调必须在 await 前捕获条目，不得在恢复后回来读本字段。
   */
  activeSessionId: string | null;
  /** one shared single-active-agent transition coordinator. */
  transitionCoordinator: AgentTransitionCoordinator<AgentHandle, AgentHandle>;
  /** Last window accepted by native. A preparing bind can change activeSessionId first. */
  deliveredWindow: BoundWindow | null;
  /** True while an in-process session switch (resume-apply) is running. */
  restartBusy: boolean;
  inputStopped: boolean;
  /**
   * requestId of the currently held input lock
   * (`input_lock` control), or null. The Rust side releases a host lock only
   * on the matching `input_unlock` — pairing acquisition and release through
   * this field keeps every lock request-ID closed exactly once.
   */
  inputLockRequestId: string | null;

  // Composer and queue
  /**
   * Serialized user-message submit lane — image
   * admission latency must never let a later submit overtake an earlier one
   * (DSH queues followups in call order).
   */
  submitLane: SubmitLane;
  pendingQueueWake?: Agent;
  /** presentation metadata + Inbox/local-staging merge (never durable authority). */
  queueProjection: SubmissionQueueProjection;

  // Status projections
  accountBalance?: import('./account-balance.js').AccountBalance;

  // These are convenience getters installed by `installWindowReadViews`; they
  // derive from the live table and never hold or accept per-session state.
  // They exist for synchronous active-window consumers (and test fixtures);
  // async callbacks must capture the entry before an await instead.
  readonly session: Session | null;
  readonly handle: AgentHandle | null;
  readonly configStore: ConfigStore | null;
  readonly commandBridge: CommandBridge | null;
  readonly approvalAnswerer: ApprovalAnswerer | null;
  readonly questionBridge: QuestionBridge | null;
  readonly snapshotBuilder: RuntimeSnapshotBuilder | null;
  readonly workSurfaces: WorkSurfaceBridge | null;
  readonly disposeListener: (() => boolean) | null;
  readonly disposeVisibilityWatch: (() => void) | null;
  readonly disposeCommands: (() => void) | null;
  readonly disposeSnapshotTimer: (() => void) | null;
  readonly recomputeConfigs: (() => void) | null;
  readonly batcher: EventBatcher | null;
  readonly lastSeq: number;
}

/** 活会话表惰性取表（组合根与测试夹具未列 `liveSessions` 时现建；同
 * `projectionFor` 的 house 先例 —— 生产路径全部经 bind/teardown 走这里）。 */
export function liveTableOf(state: RuntimeState): Map<string, LiveSessionEntry> {
  return state.liveSessions ?? (state.liveSessions = new Map<string, LiveSessionEntry>());
}

/**
 * 当前窗口的活会话表条目（**同步** active-window 查找）。`activeSessionId`
 * 只是选择器；所有 per-session 资源仍只存在于返回的条目里。异步回调不得在
 * await 之后调用本函数来恢复身份 —— 它们必须在 await 前捕获条目本身。
 */
export function currentLiveEntryOf(state: RuntimeState): LiveSessionEntry | null {
  const id = state.activeSessionId;
  if (typeof id !== 'string' || id.length === 0) return null;
  return liveTableOf(state).get(id) ?? null;
}

/** Synchronous active-window convenience reads (read-only; no mirror state). */
export function activeSessionOf(state: RuntimeState): Session | null {
  return currentLiveEntryOf(state)?.session ?? null;
}

export function activeHandleOf(state: RuntimeState): AgentHandle | null {
  return currentLiveEntryOf(state)?.handle ?? null;
}

export function activeModelSelectionOf(state: RuntimeState): Readonly<ModelSelection> | undefined {
  return activeHandleOf(state)?.agent.model.current();
}

export function sameModelSelection(
  a: Readonly<ModelSelection> | undefined,
  b: Readonly<ModelSelection> | undefined,
): boolean {
  return a?.provider === b?.provider && a?.model === b?.model && a?.reasoningEffort === b?.reasoningEffort;
}

/**
 * Install the read-only current-window view on a RuntimeState object. Each
 * property is a getter over `currentLiveEntryOf`; there is no writable mirror.
 * Idempotent (tests may install it after constructing a fixture).
 */
export function installWindowReadViews(state: RuntimeState): void {
  const define = (name: string, get: () => unknown): void => {
    Object.defineProperty(state, name, { configurable: true, enumerable: true, get });
  };
  define('session', () => activeSessionOf(state));
  define('handle', () => activeHandleOf(state));
  define('configStore', () => currentLiveEntryOf(state)?.configStore ?? null);
  define('commandBridge', () => currentLiveEntryOf(state)?.commandBridge ?? null);
  define('approvalAnswerer', () => currentLiveEntryOf(state)?.approvalAnswerer ?? null);
  define('questionBridge', () => currentLiveEntryOf(state)?.questionBridge ?? null);
  define('snapshotBuilder', () => currentLiveEntryOf(state)?.snapshotBuilder ?? null);
  define('workSurfaces', () => currentLiveEntryOf(state)?.workSurfaces ?? null);
  define('disposeListener', () => currentLiveEntryOf(state)?.disposeListener ?? null);
  define('disposeVisibilityWatch', () => currentLiveEntryOf(state)?.disposeVisibilityWatch ?? null);
  define('disposeCommands', () => currentLiveEntryOf(state)?.disposeCommands ?? null);
  define('disposeSnapshotTimer', () => currentLiveEntryOf(state)?.disposeSnapshotTimer ?? null);
  define('recomputeConfigs', () => currentLiveEntryOf(state)?.recomputeConfigs ?? null);
  define('batcher', () => currentLiveEntryOf(state)?.batcher ?? null);
  define('lastSeq', () => {
    const id = state.activeSessionId;
    return id === null ? -1 : state.sessionWatermarks?.get(id) ?? -1;
  });
}

/**
 * 按会话投递水位记账。原全局单值 `lastSeq` 的按会话取代；
 * `lastSeq` 字段保留为「当前会话」镜像，仅供不可触碰消费方（actions.ts
 * resync 重折算、burst 探针），由调用点与本表锁步更新 —— 记账权威在这三个
 * helper 背后的表里。读写是 `RuntimeState` 选择器/表的纯访问，因此与
 * `liveTableOf` 同住本模块。
 */

/** 读指定会话的投递水位；无账（未入账/旧夹具）按 -1 折 —— 与旧单字段初始
 * 值同语义（首个 durable seq = 0 ⇒ expected = 0）。 */
export function sessionWatermark(state: RuntimeState, sessionId: string): number {
  return state.sessionWatermarks?.get(sessionId) ?? -1;
}

/** 推进指定会话的水位（max 语义与旧单字段一致；惰性建账，会话间互不干扰
 * —— A 会话的账目永不参与 B 会话的 duplicate 判定）。 */
export function advanceSessionWatermark(state: RuntimeState, sessionId: string, seq: number): void {
  const table = state.sessionWatermarks ?? (state.sessionWatermarks = new Map<string, number>());
  table.set(sessionId, Math.max(table.get(sessionId) ?? -1, seq));
}

/** 按会话清账（幂等）。清账点 = 切换 dispose 路径（disposeSourceHandle 清
 * 源会话、cleanupTarget 清失败目标）—— 账目不跨绑定残留。 */
export function clearSessionWatermark(state: RuntimeState, sessionId: string): void {
  state.sessionWatermarks?.delete(sessionId);
}

/** 当前会话的 cwd（唯一权威：`SessionHeader.cwd`，不是进程启动目录）。 */
export function currentSessionCwdOf(state: RuntimeState): string | undefined {
  const cwd = (activeSessionOf(state) as { header?: { cwd?: unknown } } | null)?.header?.cwd;
  return typeof cwd === 'string' && cwd.trim().length > 0 ? cwd.trim() : undefined;
}

/** 当前绑定会话的呈现地址（无绑定/空 id → undefined = 不盖章，
 * 两侧缺省语义按当前活动会话处理）。 */
export function currentSessionIdOf(state: RuntimeState): string | undefined {
  const id = state.activeSessionId;
  if (typeof id === 'string' && id.length > 0) return id;
  return undefined;
}

/** 一个会话的按会话待确认面（审批 + 提问的未决标识枚举）。 */
export interface SessionPendingConfirmations {
  sessionId: string;
  /** 未决审批 key（`ApprovalAnswerer.keyOf`：callId ?? toolName）。 */
  approvals: string[];
  /** 未决提问 requestId（进程唯一）。 */
  questions: string[];
}

/**
 * 按会话待确认表 —— 每个活会话的未决审批 key 与未决提问
 * requestId 的**计算视图**，读源是各条目桥自己的 pending 账（waterfall
 * promise 的归属登记；不落第二份状态、无锁步维护）。N 合同 3/4 的「零永久
 * 搁置可枚举」核查面 + 切片内状态行提示段（`waiting` 半字段）的唯一
 * 数据源： 按「该会话是否有挂起审批/提问」消费本视图，不得另建账本。
 * 进程重启 = 全新内存态（桥与表都为空；N 合同 4 尾半：提问随请求消失、
 * 不做持久化恢复）。 */
export function pendingConfirmationsOf(state: RuntimeState): SessionPendingConfirmations[] {
  const out: SessionPendingConfirmations[] = [];
  for (const entry of liveTableOf(state).values()) {
    const approvals = entry.approvalAnswerer?.pendingKeys() ?? [];
    const questions = entry.questionBridge?.pendingRequestIds() ?? [];
    if (approvals.length === 0 && questions.length === 0) continue;
    out.push({ sessionId: entry.sessionId, approvals, questions });
  }
  return out;
}
