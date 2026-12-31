import { type ThemeSetting } from "./theme.js";
import type { DisplayEffective, DisplayItemId, DisplayPresetId } from './display-catalog.js';
import { resolveStatusEffective } from './status-catalog.js';
import type { StatusItemId } from './status-catalog.js';
import { normalizeSettingsScope } from './schema.js';
import type { VisibilityPatch } from './schema.js';
import type { SessionForkSource, SessionListEntry, SessionListPruneOptions, SessionListState } from './user-settings.js';
import { languageOptionLabel } from '../i18n.js';
import type { LanguageSetting } from './language.js';
import { type WorkspaceSettings } from './workspace.js';
import type { JobOutputThrottleLayer, JobOutputThrottleSetting, SessionStartupLayer, SessionStartupSetting, StartupModeLayer, StartupModeSetting } from './schema.js';
/** 保存作用域（显示名：当前会话 / 项目 / 用户）。 */
export type ScopeId = 'session' | 'project' | 'user';
/** picker 的作用域单选集合（顺序即展示顺序）。 */
export declare const SCOPE_IDS: readonly ScopeId[];
/** 作用域显示名（command_result 反馈文案用； 双语查表）。 */
export declare const SCOPE_LABELS: Record<ScopeId, string>;
/**
 * language 层解析 precedence：schema default（`system`）< user <
 * project < session。后层只覆盖声明字段。返回 effective language 设置值
 * （非 locale；`system` 的 locale 解析在 `localeForSetting`）。
 */
export declare function resolveLanguageEffective(layers: readonly (LanguageLayer | null | undefined)[]): LanguageSetting;
/** language 设置项的显示名（反馈文案用）。 */
export { languageOptionLabel as languageSettingLabel };
/** 显示配置的某一层：preset（保存 preset 名）+ 可选 items 覆盖。 */
export interface DisplayLayer {
    preset?: DisplayPresetId;
    items?: Partial<Record<DisplayItemId, boolean>>;
    overrides?: Partial<Record<DisplayItemId, boolean>>;
}
/** 状态行配置的某一层：逐项开关（只覆盖声明字段）。 */
export interface StatusLayer {
    items?: Partial<Record<StatusItemId, boolean>>;
}
/** 界面语言层（`system|zh|en`；`system` = 跟随系统）。 */
export interface LanguageLayer {
    language?: LanguageSetting;
}
/** 启动模式层（`fullscreen|minimal|remember`）。 */
export type { StartupModeLayer, StartupModeSetting };
/** 会话启动行为层（`claim|new`）。 */
export type { SessionStartupLayer, SessionStartupSetting };
/**
 * 启动模式层解析 precedence：schema default（`fullscreen`）
 * < user < project < session。后层只覆盖声明字段。
 */
export declare function resolveStartupModeEffective(layers: readonly (StartupModeLayer | null | undefined)[]): StartupModeSetting;
/**
 * 会话启动行为解析 precedence：schema default（`claim`）< composition base <
 * user < project。**没有 session 层**——该设置决定的是「下一次启动怎么建
 * 会话」，而本进程的会话在解析时已经存在（（三））。
 */
export declare function resolveSessionStartupEffective(layers: readonly (SessionStartupLayer | null | undefined)[]): SessionStartupSetting;
/** `ctx.settings` user 层的 duck-typed 面（只消费 get/update）。
 * 0.1.7-rc.2 生产实现是 `UserSettingsLayer`（volatile 配置 ref 现读 +
 * `ctx.settings.update(SETTINGS_NS, patch)` 写）。 */
export interface UserSettingsScopeLike {
    get(): unknown;
    update(patch: object, revision?: number): Promise<void>;
    readonly documentPath?: string;
    bindForWrite?(): UserSettingsScopeLike;
    replaceDisplayPreset?(preset: DisplayPresetId, revision: number | undefined): Promise<void>;
    commitSnapshot?(): {
        revision: number;
        section?: Record<string, unknown>;
        base?: Record<string, unknown>;
    };
    /** Raw user-layer section (presence marks a user override; never the resolved value). */
    readUserSection?(): Record<string, unknown> | undefined;
    readSessionList?(): SessionListState | undefined;
    readSessionListEntry?(sessionId: string): SessionListEntry | undefined;
    writeSessionOpened?(sessionId: string, at: number): Promise<boolean>;
    writeSessionSeenBatch?(seen: ReadonlyMap<string, number>): Promise<boolean>;
    writeSessionSeen?(sessionId: string, seq: number): Promise<boolean>;
    writeSessionForkSource?(source: SessionForkSource): Promise<boolean>;
    pruneSessionList?(options: SessionListPruneOptions): Promise<readonly string[]>;
}
/** Raw user-layer thinking read outcome (see `ConfigStore.thinkingUserRead`). */
export type ThinkingUserRead = {
    status: 'set';
    collapsed: boolean;
} | {
    status: 'unset';
} | {
    status: 'unreadable';
};
/**
 * Resolve the effective thinking default from one raw user read. An unreadable
 * read keeps `previous` (the last known value) instead of falling back to
 * `auto`; only a genuine absence means auto.
 */
export declare function resolveThinkingDefaultFromRead(read: ThinkingUserRead, previous: 'auto' | 'expanded' | 'collapsed'): 'auto' | 'expanded' | 'collapsed';
/** `/settings` 面板四个字段（批量写 / scope 回读的字段域； 增 jobOutputThrottle）。 */
export type SettingsBatchFieldId = Exclude<SettingsFieldId, 'presetDefault' | 'model'>;
/** 一次批量写携带的字段值（只携带请求中合法归一化后的字段）。 */
export type ScalarSettingsPatch = {
    presentEnabled?: boolean;
    language?: LanguageSetting;
    theme?: ThemeSetting;
    startupMode?: StartupModeSetting;
    sessionStartup?: SessionStartupSetting;
    jobOutputThrottle?: JobOutputThrottleSetting;
    showTimeline?: boolean;
};
/**
 * Read the raw user-layer thinking value through a duck-typed settings scope.
 * `unreadable` covers a missing seam, a missing `dsh-build` descriptor
 * (schema/fiber unavailable) and a throwing `describe()`; callers must keep
 * the last committed value rather than treating it as `unset`/auto.
 */
export declare function readThinkingUser(scope: UserSettingsScopeLike | null): ThinkingUserRead;
export type SettingsSource = ScopeId | 'default';
export type SavedUserSettings = {
    raw?: Record<string, unknown>;
    resolved: ReturnType<typeof normalizeSettingsScope>;
    presentEnabled: boolean;
};
export type SettingsSections = Partial<Record<'project' | 'user', Record<string, unknown>>>;
export type AdoptedSettings = {
    display: DisplayEffective;
    status: ReturnType<typeof resolveStatusEffective>;
    language: LanguageSetting;
    theme: ThemeSetting;
    jobOutputThrottle: JobOutputThrottleSetting;
    showTimeline: boolean;
    presentEnabled: boolean;
    sources: Partial<Record<SettingsBatchFieldId, SettingsSource>>;
};
/**
 * 三层配置存储。session 层在内存；project 层读写 `.dsh-build/settings.yaml`；
 * user 层经宿主 settings 表单缝（可为 null —— 服务缺失时该层为空）。
 */
export declare class ConfigStore {
    private readonly userScope;
    private readonly cwd;
    private sessionDisplay;
    private sessionStatus;
    private sessionScalars;
    private displayPresetOrigin?;
    private readonly displayItemOrigins;
    private readonly statusItemOrigins;
    private adopted;
    private observedUserThrottle;
    get current(): AdoptedSettings | null;
    observeSessionTheme(cwd: string | undefined, current: () => ThemeSetting | undefined): () => ThemeSetting | undefined;
    readSavedUserSettings(): SavedUserSettings;
    readProjectSection(): Record<string, unknown> | undefined;
    private readSavedSettings;
    adoptLatest({ allowBootFallback }?: {
        allowBootFallback?: boolean | undefined;
    }): boolean;
    private adoptSettings;
    observeNoiseReduction(): boolean;
    constructor(userScope: UserSettingsScopeLike | null, cwd: () => string | undefined);
    /** Session-list preferences have only the existing user layer, no overlay/cache. */
    readSessionList(): SessionListState | undefined;
    readSessionListEntry(sessionId: string): SessionListEntry | undefined;
    writeSessionOpened(sessionId: string, at: number): Promise<boolean>;
    writeSessionSeenBatch(seen: ReadonlyMap<string, number>): Promise<boolean>;
    writeSessionSeen(sessionId: string, seq: number): Promise<boolean>;
    writeSessionForkSource(source: SessionForkSource): Promise<boolean>;
    /** cleanup: only the user layer holds these entries; absent seam = no-op. */
    pruneSessionList(options: SessionListPruneOptions): Promise<readonly string[]>;
    /** user 层 display（从 scope 解析值实时读取；legacy flat 键已并入）。 */
    displayUser(): DisplayLayer;
    /** user 层 status。 */
    statusUser(): StatusLayer;
    /** project 层 display（文件缺失/坏文件时为 null，层为空）。 */
    displayProject(): DisplayLayer | null;
    /** project 层 status。 */
    statusProject(): StatusLayer | null;
    /** session 层 display（内存）。 */
    displaySession(): DisplayLayer;
    /** session 层 status（内存）。 */
    statusSession(): StatusLayer;
    explicitSessionAppearance(): {
        display: DisplayLayer;
        status: StatusLayer;
    };
    /** user 层 language（从 scope 解析值实时读取）。 */
    languageUser(): LanguageLayer;
    /** project 层 language（文件缺失/坏文件时为 null，层为空）。 */
    languageProject(): LanguageLayer | null;
    /** session 层 language（内存）。 */
    languageSession(): LanguageLayer;
    explicitSessionScalars(): ScalarSettingsPatch;
    /** user 层 startupMode（从 scope 解析值实时读取）。 */
    startupModeUser(): StartupModeLayer;
    /** project 层 startupMode（文件缺失/坏文件时层为空）。 */
    startupModeProject(): StartupModeLayer | null;
    /** 会话启动行为 user 层（从 scope 解析值实时读取）。 */
    sessionStartupUser(): SessionStartupLayer;
    /** 会话启动行为 project 层（文件缺失/坏文件时层为空）。 */
    sessionStartupProject(): SessionStartupLayer | null;
    /** user 层 jobOutputThrottle（volatile ref 现读）。 */
    jobOutputThrottleUser(): JobOutputThrottleLayer;
    /** project 层 jobOutputThrottle（文件缺失/坏文件时层为空）。 */
    jobOutputThrottleProject(): JobOutputThrottleLayer | null;
    /** session 层 flat visibility（目前只有 `showTimeline`；thinking 不再有会话层）。 */
    visibilitySession(): VisibilityPatch;
    /**
     * 用户级 thinking 默认态：只读 raw user section。`set` = 用户显式值
     * （`true` = 收起 / `false` = 展开）；`unset` = 无持久用户值（`auto`，保持
     * 既有产品行为）；`unreadable` = 宿主读面失败，调用方必须保留已有状态，
     * **不得**把它当作 `auto`。不读 project/session 旧覆盖，也不把 schema
     * default 当作用户值。
     */
    thinkingUserRead(): ThinkingUserRead;
    get userSettings(): UserSettingsScopeLike | null;
    projectSettingsPath(): string;
    readUserSettingsLayer(): Record<string, unknown> | undefined;
    readProjectSettingsLayer(): WorkspaceSettings | null;
    reconcileScalarSettings(project: WorkspaceSettings | null, user?: Record<string, unknown> | undefined): void;
    private resolvedUserSettings;
    applyScalarSettings(patch: ScalarSettingsPatch, scope: ScopeId): void;
    applyDisplaySettings(layer: DisplayLayer, target: ScopeId, preserve: (id: DisplayItemId) => boolean): void;
    applyStatusSettings(layer: StatusLayer, target: ScopeId): void;
}
/** `display_picker` 载荷：catalog 分组 + current（preset + 完整 items）+ scopes
 * + presets（预设 → 完整 items 快照，Rust 侧导航即预览数据源；custom 恒空表，
 * 预览由 Rust 的勾选工作副本承担）。
 *
 * **负向契约**：`language`、`startupMode`、
 * `sessionStartup` 三行已迁入 `/settings` 浮层，`/display` 的载荷、动作、
 * handler 与 Rust picker 四层都不得再携带或渲染它们。 */
export type AppearanceScopeValue = {
    preset?: DisplayPresetId;
    items: Record<string, boolean>;
    explicit?: import('../types.js').JsonValue;
};
export type AppearanceScopeValues = Partial<Record<ScopeId, AppearanceScopeValue>>;
export type DisplayPickerPayload = {
    catalog: {
        groups: Array<{
            id: string;
            label: string;
            items: Array<{
                id: DisplayItemId;
                label: string;
                locked: boolean;
            }>;
        }>;
    };
    current: {
        preset: DisplayPresetId;
        items: Record<DisplayItemId, boolean>;
    };
    scopes: ScopeId[];
    scopeValues?: AppearanceScopeValues;
    revision?: number;
    presets: Array<{
        id: DisplayPresetId;
        items: Record<DisplayItemId, boolean>;
    }>;
};
/** 构造 `display_picker` 载荷（current 取 effective 显示配置；字段位与 Rust
 * `ConfigPicker::from_payload` 读取的键对齐）。 */
export declare function buildDisplayPickerPayload(effective: DisplayEffective, scopes?: readonly ScopeId[]): DisplayPickerPayload;
/** `/settings` 浮层的稳定字段 id。
 * thinking 默认态是用户级 `/thinking on|off`，不再是本面板字段。 */
export type SettingsFieldId = 'model' | 'aux-model' | 'display' | 'status' | 'language' | "theme" | 'startupMode' | 'sessionStartup' | 'jobOutputThrottle' | 'presentEnabled' | 'presetDefault';
/** 字段类型： 只有 Bool 与 Enum（`string`/`int` 留给将来的 EditingValue）。 */
export type SettingsFieldKind = 'bool' | 'enum' | 'action';
/** 一个字段的呈现描述（label 已本地化；Rust 只渲染，不推导）。type alias 而非
 * interface —— TS 隐式索引签名要求，才能直接赋给 `PresentationEvent.payload:
 * JsonValue`（与 display/status 载荷同一约定）。 */
export type SettingsFieldPayload = {
    id: SettingsFieldId;
    label: string;
    kind: SettingsFieldKind;
    value: string | boolean;
    labels?: Record<'zh' | 'en', string>;
    source?: SettingsSource;
    scopeValues?: Partial<Record<ScopeId, {
        value: string | boolean;
        inherited?: true;
        source?: SettingsSource;
        explicit: string | boolean | null;
    }>>;
    options?: Array<{
        id: string;
        label: string;
        labels?: Record<'zh' | 'en', string>;
    }>;
    saveScope?: ScopeId;
};
/** `settings_picker` 载荷：有序字段表 + scope 选择 + revision 守卫。 */
export type SettingsPickerPayload = {
    fields: SettingsFieldPayload[];
    scopes: ScopeId[];
    /** 当前选中的保存 scope（`/settings` 的 `s` 循环它）。 */
    scope: ScopeId;
    /** 快照版本用于面板刷新和默认预设选择器。 */
    revision: number;
    /** 面板内一行宿主反馈（可选，与 `resume_picker.notice` 同约定）。 */
    notice?: string;
};
/** 构造 `settings_picker` 载荷。`values` 由调用方按 effective 值给出
 * （本函数不做层解析，只组装呈现面）。 */
export declare function settingsLabels(key: string): Record<"zh" | "en", string>;
export declare function buildSettingsPickerPayload(options: {
    values: {
        language: LanguageSetting;
        theme?: ThemeSetting;
        startupMode: StartupModeSetting;
        sessionStartup: SessionStartupSetting;
        jobOutputThrottle: JobOutputThrottleSetting;
        presentEnabled?: boolean;
    };
    scope: ScopeId;
    revision: number;
    scopes?: readonly ScopeId[];
    scopeValues?: Partial<Record<SettingsBatchFieldId, SettingsFieldPayload['scopeValues']>>;
    sources?: AdoptedSettings['sources'];
    notice?: string;
}): SettingsPickerPayload;
/** `status_picker` 载荷：catalog 分组 + current（完整 items）+ scopes。 */
export type StatusPickerPayload = {
    catalog: {
        groups: Array<{
            id: string;
            label: string;
            items: Array<{
                id: StatusItemId;
                label: string;
            }>;
        }>;
    };
    current: {
        items: Record<StatusItemId, boolean>;
    };
    scopes: ScopeId[];
    scopeValues?: AppearanceScopeValues;
    revision?: number;
};
/** 构造 `status_picker` 载荷（current 取 effective 状态行条目）。 */
export declare function buildStatusPickerPayload(items: Record<StatusItemId, boolean>, scopes?: readonly ScopeId[]): StatusPickerPayload;
