import { type LiveSessionEntry, type RuntimeState } from './runtime/state.js';
import { ResumeNotice } from './runtime/session-startup.js';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { Session, SessionEvent } from '@deepseek-ai/dsh-session';
import type { Agent, AgentHandle, ModelSelection } from '@deepseek-ai/dsh-agent';
import type { BoundWindow, ExitDrafts, ModelPickerScope, PresentationEvent } from './types.js';
import type { ScopeId } from './config/scopes.js';
import { ToolPresenter } from './tools.js';
export declare function buildDisplayPickerControlEvent(state: RuntimeState, projection?: boolean): PresentationEvent;
/**
 * （七）: 构造 `settings_picker` 控制事件（`/settings`
 * 的数据面）。首次打开建立设置修订号，保存结算时推进。重开只读取当前修订号，
 * 普通编辑使用显式字段基线；默认预设选择器单独核对打开请求的面板修订号。
 */
export declare function buildSettingsPickerControlEvent(state: RuntimeState, notice?: ResumeNotice, projection?: boolean): PresentationEvent;
export declare function pushConfigSettlement(state: RuntimeState, origin: {
    sessionId: string;
    generation: number;
}, settlement: {
    requestId: string;
    saved: Partial<Record<ScopeId, Record<string, string | boolean>>>;
    unverified?: Partial<Record<ScopeId, Record<string, string | boolean>>>;
    text: string;
    compact?: string;
    outcome: 'success' | 'warning' | 'error';
    pending: boolean;
    waitingScope?: ScopeId;
}): void;
export declare function refreshConfigSurface(state: RuntimeState, surface: import('./types.js').ConfigSurface): void;
export declare function projectSettingsPicker(state: RuntimeState): void;
/** 构造 `status_picker` 控制事件（读取当前 effective 状态行条目）。 */
export declare function buildStatusPickerControlEvent(state: RuntimeState, projection?: boolean): PresentationEvent;
/**
 * `/usage` 只读面板：只请求打开面板，载荷为空。面板直接读取 live
 * `status_snapshot`（单一事实源），TS 不另发统计快照。
 */
export declare function buildUsageControlEvent(_state: RuntimeState): PresentationEvent;
/** 每个已结束回合都包含其 `turn/end`，确认时再核对来源与截点。 */
export declare function buildRewindPickerControlEvent(state: RuntimeState): PresentationEvent;
/**
 * bare `/jump` control event. No target/pre-fill; the Rust picker folds
 * rows from its own turn anchors, previews locally and confirms with zero
 * TuiAction (Session Log untouched).
 */
export declare function buildJumpPickerControlEvent(_state: RuntimeState): PresentationEvent;
/**
 * The live session id, read off the runtime state (presentation identity only —
 * no Context/service objects leave the plugin).
 */
/** 徽标/快照的 live 权限事实：`preset` 恒在（`current(session)` 全值域）；
 * `sandbox`/`name` 尽力折出（缺省 = 该面不可用，逐项降级）。 */
export interface CurrentPermissionFact {
    preset: string;
    sandbox?: string;
    /** 宿主 `optionOf(preset).name` 透传（未映射第三方贡献预设的徽标与列表面一致）。 */
    name?: string;
}
/**
 * current 现读与沙箱判定解耦。宿主 `resolve(name)` 对
 * derived `custom`（非配置、非 live auto）**必抛**（装机
 * dsh-permission-presets lib/index.js:313）——旧实现把它当整体失败，custom
 * 会话的徽标整段消失。现在：`current(session)` 有值即出事实（custom 直接以
 * currentValue 呈现）；沙箱独立取——可解析 preset 经 `resolve`，custom/
 * 未知名落在 catch（合法路径，非失败），沙箱缺省由消费方逐项降级。官方
 * `optionOf` 名透传（徽标与列表面同源）。
 */
export declare function computeCurrentPermission(ctx: Context, state: RuntimeState, session?: Session | null): CurrentPermissionFact | null;
/**
 * 当前模型图片能力探测（composer gate 数据源）。经官方 llm seam
 * resolveModelInfo 读 inputModalities；缺失 / 异常一律 'unknown'（不阻断）。
 */
export declare function resolveCapability(ctx: Context, provider: string, model: string): Promise<'supported' | 'unsupported' | 'unknown'>;
/** 推送 `model_detail`（先探测 capability，再推 control 事件）。 */
export declare function pushModelDetail(ctx: Context, state: RuntimeState, provider: string, model: string): Promise<void>;
/** Capture the displayed Agent before an asynchronous model query. */
export declare function captureSurfaceOwnership(state: RuntimeState): {
    entry: LiveSessionEntry | null;
    handle: AgentHandle | undefined;
    generation: number;
};
export declare function surfaceOwnershipHeld(state: RuntimeState, owned: ReturnType<typeof captureSurfaceOwnership>): boolean;
/**
 * LLM 能力面的只读折取 helper —— 精确 provider/model 的
 * reasoning efforts 枚举（`resolveModelInfo.reasoning.efforts` 的 id 列表）。
 * 服务缺失/失败返回 null（调用方 fail-closed，不猜测）；目录外模型同样可查
 * （resolveModelInfo 独立于 advisory catalog，不做路由校验）。
 */
export declare function resolveRouteInfo(ctx: Context, provider: string, model: string): Promise<import("@deepseek-ai/dsh-llm").LlmResolvedModelInfo | null>;
export declare function buildModelPickerFlatEvent(ctx: Context, state: RuntimeState): Promise<PresentationEvent>;
export declare function pushModelPickerResult(state: RuntimeState, result: {
    stage: 'failed';
    requestId: string;
    text?: string;
    outcome?: 'warning' | 'error';
} | {
    stage: 'resolved';
    requestId: string;
    provider: string;
    model: string;
    revision: number;
} | {
    stage: 'reasoning';
    requestId?: string;
    provider: string;
    model: string;
    revision: number;
    scope: ModelPickerScope;
    efforts: readonly {
        id: string;
        name: string;
        description?: string;
    }[];
    saved?: Readonly<ModelSelection>;
}): void;
/**
 * （数据面）：`/permission` picker 事件 —— 数据源从
 * `pp.names` 静态快照改为进程级 `catalog()` 实时内容（`options` contribution
 * 序，含 live `auto`；条件性预设按 catalog 在场/缺席两态，不做名字静态推导），
 * 载荷携带 `defaultPreset` 供 Rust 标记默认项。`revision` 改挂
 * `permissionCatalogRevision`（catalog 代际：每次构建自增 + catalog-changed
 * 时随环重推推进）—— Rust 危险确认门的「确认瞬间重验」以它对照环的新旧。
 * 每项 sandbox/approval 仍经官方 `resolve` 折出（危险确认门的判定依据）；
 * 显示名经 `permissionPresetDisplayName` 本地化（zh 表含 `auto`）。服务缺失
 * （当前组合不提供权限控制）→ command_result 说明，不崩。（export 供测试面。）
 */
export declare function buildPermissionPickerEvent(ctx: Context, state: RuntimeState): PresentationEvent;
/**
 * `permission_presets` 环数据面事件 —— 与 picker
 * 载荷同形但**不开浮层**，Rust Shift+Tab 权限循环由此运行时构建环（起
 * 数据源是 catalog() 实时内容；跳 custom；危险预设受确认面保护）。服务缺失
 * （当前组合不提供权限控制）返回 null：环不可用，静默跳过（区别于 picker
 * 的显式 command_result 说明——启动数据面不打扰）。（export 供测试面。）
 */
export declare function buildPermissionPresetsEvent(ctx: Context, state: RuntimeState): PresentationEvent | null;
/**
 * `permission-presets/catalog-changed` 的即时刷新面 ——
 * 环数据面重推（Rust 下一轮 Shift+Tab 停靠点正确 + 危险确认门的 catalog
 * 代际推进）+ 快照刷新（composer 常驻徽标在一个事件循环内跟随；catalog
 * 收缩/扩张可能改变 `current` 的解析结果，如 live auto 撤销后落回 preset/
 * custom）。服务缺席静默跳过（启动数据面不打扰）。tuiReady 前（启动 picker
 * TUI 阶段）不推——与 pushControlNew 的 ready 门控一致。
 */
export declare function refreshPermissionCatalogSurfaces(ctx: Context, state: RuntimeState): void;
/** The read-only Session surface used by the resync product path. */
export declare function buildResyncEvent(session: SessionSnapshotSource, tools: ToolPresenter | null, { window, fromSeq, origin, log }: {
    window: BoundWindow;
    fromSeq: number;
    origin: 'rust-request' | 'host-gap';
    log?: readonly SessionEvent[];
}): PresentationEvent;
/**
 * Full ordered teardown, then request the launcher-provided app exit. The exit
 * code is the durability verdict: 0 only when every owned session's public
 * flush participated; 1 when flush failed, did not participate, or coverage
 * was unproven. A second quit while the first is still running joins the same
 * teardown promise, so it can never exit 0 ahead of the flush.
 */
export declare function requestQuit(ctx: Context, state: RuntimeState, logger: Logger, drafts?: ExitDrafts): void;
export declare function requestFileReferences(ctx: Context, state: RuntimeState, logger: Logger, query: string, revision: number, sessionId?: string, pathOnly?: boolean | 'diff-path'): void;
export declare function queryFileReferences(ctx: Context, logger: Logger, agent: Agent, query: string, revision: number, pathOnly: boolean | 'diff-path', signal: AbortSignal, deliver: (event: PresentationEvent) => void): void;
/** Route one TuiAction from the Rust TUI into Cordis/DSH. Exported for the
 * submit-lane ordering tests (the wiring itself is pinned — a detached image
 * admission that overtakes a later text submit is exactly the defect). */
interface SessionSnapshotSource {
    snapshotEvents(): readonly SessionEvent[];
    seq: number;
}
export {};
/** Build a control-plane snapshot suffix from the sole authoritative Session
 * Log. This is used both for JS firehose gaps and Rust ingress overflow. */
