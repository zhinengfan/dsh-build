import type { ThemeSetting } from "./theme.js";
/**
 * dsh-build — DSH 0.1.7-rc.2 settings seam adapter.
 *
 * The old seam (`ctx.settings.register(ns, schema, { base })` → `SettingsScope`
 * with `get`/`update`/`watch`) is GONE at 0.1.7-rc.2. The host replacement:
 * the plugin's exported `Config` schema IS its settings declaration, the user
 * layer lives in the active profile's patch for the plugin's entry, and
 * `ctx.settings` (`SettingsForms`) projects the schema into forms and edits
 * the patch. Fields declared `.volatile()` resolve to stable `Volatile<T>`
 * references inside the plugin's own `config` object; a volatile-only patch
 * write hot-commits into those references without remounting the plugin
 * (`cordis-plugin-loader._commitVolatile` re-resolves the full config through
 * the schema first, so an invalid value is logged and the references stay
 * unchanged).
 *
 * This module adapts that seam to the shapes the rest of the plugin already
 * consumes:
 * - `liveSettingsOf(config)` reads the volatile references into the whole
 *   namespace-shaped object `normalizeSettingsScope` expects (the resolved
 *   defaults + composition base + user layer — one merged value now);
 * - `UserSettingsLayer` implements the `UserSettingsScopeLike` face of
 *   `ConfigStore` (`get()` / `update(patch)`), writing through the sanctioned
 *   `ctx.settings.update` form seam;
 * - `watchUserSettings` replaces the old scope watch with the host's
 *   `settings/document-updated` event, filtered to our own entry.
 */
import type { Context } from '@deepseek-ai/cordis';
import type { SettingsPathOp } from '@deepseek-ai/dsh-settings';
import type { Logger } from '@deepseek-ai/cordis';
import type { PluginConfig, DisplaySectionValue, StatusSectionValue } from '../types.js';
import type { LanguageSetting } from './language.js';
import type { JobOutputThrottleSetting, SessionStartupSetting, StartupModeSetting } from './schema.js';
/**
 * The plugin's own profile entry id (= the settings namespace key). It is the
 * `id` of the dsh-build row in the bundle patch (`cordis.patch.yml`), which is
 * the same string the old `settings.register('dsh-build', …)` namespace used.
 * `ctx.settings.update/describe` address entries by this id.
 */
export declare const SETTINGS_NS = "dsh-build";
/** User preferences only; pin state remains owned by workspaceRegistry. */
export interface SessionListEntry {
    lastOpenedAt?: number;
    /** -1 is the empty-log baseline; durable activity sequence numbers start at 0. */
    lastSeenSeq?: number;
    /** Direct source of a fork persisted by dsh-build. Used by /resume only. */
    forkSourceId?: string;
    /**
     * Reserved precise "first absent" anchor. The F- cleanup is
     * the approximate timestamp rule, so nothing writes this field;
     * the planner reads it when present only to delay a delete.
     */
    missingSince?: number;
}
export type SessionListState = Record<string, SessionListEntry>;
export interface SessionForkSource {
    childId: string;
    sourceId: string;
}
/** 未置顶条目的保留窗口（连续缺席 ≥30 天）。 */
export declare const SESSION_LIST_UNPINNED_RETENTION_MS: number;
/** 置顶条目的保留窗口（连续缺席 ≥90 天）。 */
export declare const SESSION_LIST_PINNED_RETENTION_MS: number;
/** The facts one complete sync supplies to the cleanup planner. */
export interface SessionListPruneOptions {
    /**
     * Every session id the complete sync reported (one-shot subagents included):
     * an id in here still exists, so its metadata is never touched.
     */
    presentSessionIds: ReadonlySet<string>;
    /**
     * The host registry-global pin set. The caller must only prune when this
     * surface resolved: without it the 90-day window cannot be chosen, and a
     * 30-day delete of a pinned entry would break the contract.
     */
    pinnedSessionIds: ReadonlySet<string>;
    /**
     * The host archive set, when the surface resolved. Archived rows are in the
     * persistence list too, but an archived id is never pruned: archive does not
     * participate in cleanup. The frame caller additionally refuses to prune at
     * all while this surface is unavailable (it cannot verify "absent but
     * archived", and a delete is irreversible); keeping the field optional lets
     * the pure planner express that absence.
     */
    archivedSessionIds?: ReadonlySet<string>;
    /** Clock override (epoch ms); defaults to `Date.now()` at the call site. */
    now?: number;
}
/**
 * Pure cleanup decision: the session ids whose `sessionList` entries may be
 * unset. The caller performs the write; nothing here mutates its input.
 *
 * `entries` must be one live snapshot of the user layer, and
 * `presentSessionIds` one COMPLETE sync: a partial sync only produces fewer
 * present ids, so the "complete" gate belongs to the caller (see
 * `gatherPickerSnapshot().complete`).
 */
export declare function planSessionListPrune(entries: SessionListState, options: SessionListPruneOptions & {
    now: number;
}): string[];
/** The resolved live values of every volatile settings field (a fresh plain object per call). */
export interface LiveSettings {
    presentEnabled?: boolean;
    showTool?: boolean;
    showThinking?: boolean;
    thinkingCollapsed?: boolean;
    showTurn?: boolean;
    showStep?: boolean;
    /** Fullscreen turn-rail preference (flat visibility chain). */
    showTimeline?: boolean;
    display?: DisplaySectionValue;
    status?: StatusSectionValue;
    language?: LanguageSetting;
    theme?: ThemeSetting;
    startupMode?: StartupModeSetting;
    sessionStartup?: SessionStartupSetting;
    jobOutputThrottle?: JobOutputThrottleSetting;
}
/**
 * `login.autoProfiles.<pi-ai 目录 id> → true`（登录自动启用的归属
 * 标记；键存在即「该 provider 的 llm-pi-ai profile `{}` 是本插件写的」）。
 * 与 `Config` 的 `LoginAttributionSchema`（src/index.ts）同形。
 */
export interface LoginAttributionSection {
    autoProfiles?: Record<string, boolean>;
}
/**
 * 读 `login` 归属标记段的当前生效值。`PluginConfig`（types.ts，
 * 本切片合同冻结、不可改）还没有 `login` 列，而 Loader 按 `Config` schema
 * 已把该 volatile ref 解析到运行时 config 上 —— 经局部读取面取值，不放宽
 * 冻结面。ref 缺席（旧二进制 / 测试假 config）→ undefined。
 */
export declare function readLoginAttribution(config: PluginConfig): LoginAttributionSection | undefined;
/**
 * Read the current resolved settings (schema defaults < composition base <
 * user profile patch) out of the plugin's volatile config references. The
 * references are stable across patch writes — each `.get()` returns a fresh
 * immutable snapshot — so re-reading always observes the live values.
 */
export declare function liveSettingsOf(config: PluginConfig): LiveSettings;
/**
 * The user settings layer of `ConfigStore`: reads resolve through the live
 * references, writes go through the official `ctx.settings.update` form seam
 * (volatile-path validated, revision-guarded by the host, hot-committed into
 * the running plugin). `update` throws when the `dsh-build` entry is absent
 * from the active profile or a patched path is not volatile — the panel
 * surfaces that error instead of silently dropping the write.
 */
export declare class UserSettingsLayer {
    private readonly ctx;
    private readonly config;
    private readonly logger?;
    private readonly boundSettings?;
    private sessionListWriteTail;
    constructor(ctx: Context, config: PluginConfig, logger?: Logger | undefined, boundSettings?: Context["settings"] | undefined);
    bindForWrite(): UserSettingsLayer;
    private get settings();
    /** The whole resolved namespace object (same shape the old scope `get()` answered). */
    get(): LiveSettings;
    /**
     * The raw user-layer section only (never defaults/composition base). A field's
     * presence here marks a real user override — the distinction `/thinking`
     * needs to keep "no persisted user value" as the product's existing auto
     * behavior instead of treating the schema default as a user choice.
     */
    readUserSection(): Record<string, unknown> | undefined;
    get documentPath(): string;
    commitSnapshot(): {
        revision: number;
        section?: Record<string, unknown>;
        base?: Record<string, unknown>;
    };
    /**
     * Merge a patch into the user layer of the `dsh-build` profile entry.
     *
     * 宿主 `SettingsNamespaceView.revision` 的合同明确邀请
     * 客户端「Send it back as `expectedRevision` on a write」——现在接上：
     * describe 现读本条目 revision 作 expectedRevision 传入，并行修改活跃
     * profile patch 时宿主抛 `SETTINGS_CONFLICT`（actions.ts → 「修订冲突」
     * 措辞 + 面板重推）。该分支由此生产可达（此前不传 expected，守卫从未
     * 激活）。条目缺失时 update 本就会抛（无守卫可言），不传 expected。
     */
    update(patch: object, revision?: number | undefined): Promise<void>;
    /**
     * The revision our entry stands at in the host's current view, or
     * `undefined` while `describe()` does not expose it (the fiber is in a
     * transitional state, or the entry is not configurable). Host
     * `SettingsForms.write` compares `expectedRevision` only when it is a
     * number, so `undefined` silently turns a guarded edit into a blind one.
     */
    private settingsRevision;
    /**
     * Path edits use the same namespace and revision source as update(), but a
     * sessionList edit must NEVER fall back to an unguarded write: without
     * `expectedRevision` the host skips its conflict comparison
     * (`dsh-settings` `lib/index.js:511`) and applies our stale plan to the
     * raw config it has just reconciled from disk — which is exactly how a
     * concurrent window's fresh `lastOpenedAt`/`lastSeenSeq` entry could be
     * overwritten or deleted. A missing revision therefore fails open: a kept
     * stale entry or a dropped preference is recoverable, an unguarded unset is
     * not, and callers already treat a throw as "keep the existing state".
     */
    mutate(ops: readonly SettingsPathOp[]): Promise<void>;
    replaceDisplayPreset(preset: string, revision: number | undefined): Promise<void>;
    /** One live user-layer snapshot, never a project/session overlay or a cached list. */
    readSessionList(): SessionListState | undefined;
    readSessionListEntry(sessionId: string): SessionListEntry | undefined;
    writeSessionOpened(sessionId: string, at: number): Promise<boolean>;
    writeSessionSeen(sessionId: string, seq: number): Promise<boolean>;
    writeSessionSeenBatch(seen: ReadonlyMap<string, number>): Promise<boolean>;
    writeSessionForkSource({ childId, sourceId }: SessionForkSource): Promise<boolean>;
    /**
     * 近似清理（裁「时间戳近似」）：在调用方证明**完整**
     * 列表同步之后，删除本插件自己的陈旧 `sessionList` 条目。
     *
     * 写入走 `mutate` 的 `unset`（`update` 的深合并删不掉陈旧项，这正是
     * `mutate` 存在的理由），并排在与 opened/seen 同一条串行尾上：清理不会越过
     * 先排队的写入重读快照。冲突只重试一次（重读后重算计划， 既有合同）；
     * 任何读/写失败都 fail-open 返回 `[]` —— 删除是**不可逆**动作，宁可留一条
     * 陈旧元数据，也不在证据不足时删。
     *
     * 两个窗口/进程的并发由宿主写协议兜底：`settings.mutate` 在
     * `configEditor.edit` 的同 profile 文件锁内先 reconcile 磁盘、再比对
     * revision（装机 `dsh-config-editor/lib/index.js:72-76`、
     * `dsh-settings/lib/index.js:511`），volatile-only 增量在比对前已热提交
     * （`cordis-plugin-loader/lib/index.js:382-384`）；因此冲突后的重读看到的是
     * 另一窗口刚落盘的新值，重算计划不会再删它。revision 不可得时 `mutate`
     * 拒绝降级为无守卫写（见其注释）。快照集（present/pin/archive）仍是 gather
     * 时点值：并发置顶/归档只会影响窗口选择，不触碰置顶存储或 Session Log。
     * 返回真正提交删除的 id（调用方/测试可观察）。
     */
    pruneSessionList(options: SessionListPruneOptions): Promise<readonly string[]>;
    private writeSessionListFields;
}
/**
 * Subscribe to user-settings changes for our own entry. The host emits
 * `settings/document-updated(ns, revision)` whenever an entry's raw config or
 * page policy changes (including after every `settings.update` write), so the
 * plugin refreshes its saved settings view and checks for reduced output noise.
 * Returns the window subscription disposer.
 */
export declare function watchUserSettings(ctx: Context, onChange: () => void): () => void;
/**
 * 关闭宿主为本插件实例自动
 * 生成的设置页 —— 本插件的设置面是 `/settings` 浮层（settingsPickerEvent），
 * 抑制后宿主 describe 的 `autoGenerate` 视图不再含 `dsh-build` 条目。策略：
 * `configure` 失败（表单服务未就绪 / 实例已有 registered policy）只记 warn、
 * **不阻塞启动**（宿主自动页原样保留是可接受的降级）；返回 disposer 供
 * `ctx.effect` 卸载恢复默认。
 */
export declare function suppressHostAutoSettingsPage(ctx: Context, logger: Logger): () => void;
