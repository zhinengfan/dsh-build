import { type ThemeSetting } from "./theme.js";
/**
 * dsh-build — display-visibility settings（layering）+ Phase 2
 * 配置域 schema 扩展。
 *
 * ## Phase 1（保留，勿破坏）
 *
 * 用户配置的是信息类别。每一层（composition base / global
 * settings / workspace overlay / session overlay）携带同一 flat optional-key
 * section 形状；layering 是「后层只覆盖声明字段」的合并。
 * `VisibilityPatchSchema`、`normalizeVisibilityPatch`、
 * `resolveVisibilitySettings`、`visibilityToControlPayload` 继续可用（
 * `tests/config-layering.test.ts` 依赖）。
 *
 * ## Phase 2 （新增）
 *
 * `dsh-build` namespace 的**整体 schema**：legacy flat `show*` 键（含
 * thinkingCollapsed）+ `display: { preset, items }` + `status: { items }`。
 * `normalizeSettingsScope` 把任意层值收敛为三个 patch（legacy flat 键按
 * 契约映射为 display items：showTool→tools、showThinking→thinking、
 * showTurn→turnBoundary、showStep→stepBoundary）。`buildDisplayConfigPayload` /
 * `buildStatusConfigPayload` 生成 Rust 端 `display_config` / `status_config`
 * 控制事件载荷（version: 2）。
 *
 * 注意：载荷类型必须用 type alias（TS 隐式索引签名），才能直接赋给
 * `PresentationEvent.payload: JsonValue`。
 */
import z from '@deepseek-ai/schemastery';
import type { DisplayEffective, DisplayItemId, DisplayPresetId } from './display-catalog.js';
import type { StatusItemId } from './status-catalog.js';
import type { DisplayLayer, LanguageLayer, StatusLayer } from './scopes.js';
import type { LanguageSetting } from './language.js';
/** The user-facing visibility toggles (Phase 1). */
export interface VisibilitySettings {
    /** Show tool call/result rows (default true). */
    showTool: boolean;
    /** Show the Thinking block presence (default true). */
    showThinking: boolean;
    /** Legacy persisted user key (`true` = collapsed). The effective `/thinking`
     * default is tri-state and reads only the raw user section; this schema default
     * is not a user choice. */
    thinkingCollapsed: boolean;
    /** Show Turn markers (default false). */
    showTurn: boolean;
    /** Show Step markers (default false). */
    showStep: boolean;
    /** show the Fullscreen two-column turn rail (default false; Grok opt-in). */
    showTimeline: boolean;
}
/** Schema defaults (settled values). */
export declare const VISIBILITY_DEFAULTS: VisibilitySettings;
/**
 * Patch schema WITHOUT defaults: each layer may declare any subset of the
 * keys, and only declared keys override lower layers. Used both for the
 * `ctx.settings` namespace registration and for validating each overlay.
 */
export declare const VisibilityPatchSchema: z<Schemastery.ObjectS<NoInfer<{
    showTool: z<boolean, boolean, "plain">;
    showThinking: z<boolean, boolean, "plain">;
    thinkingCollapsed: z<boolean, boolean, "plain">;
    showTurn: z<boolean, boolean, "plain">;
    showStep: z<boolean, boolean, "plain">;
    showTimeline: z<boolean, boolean, "plain">;
}>>, Schemastery.ObjectT<NoInfer<{
    showTool: z<boolean, boolean, "plain">;
    showThinking: z<boolean, boolean, "plain">;
    thinkingCollapsed: z<boolean, boolean, "plain">;
    showTurn: z<boolean, boolean, "plain">;
    showStep: z<boolean, boolean, "plain">;
    showTimeline: z<boolean, boolean, "plain">;
}>>, "plain">;
/** One layer's declared visibility fields (unknown until validated). */
export type VisibilityPatch = Partial<VisibilitySettings>;
/** Pick only known boolean keys from an untrusted layer value (never throws). */
export declare function normalizeVisibilityPatch(value: unknown): VisibilityPatch;
/**
 * layering: schema defaults < composition base < global settings
 * (official `ctx.settings`) < workspace overlay < session overlay. Later
 * layers override ONLY the fields they declare.
 */
export declare function resolveVisibilitySettings(base: VisibilityPatch, global: VisibilityPatch, workspace: VisibilityPatch, session: VisibilityPatch): VisibilitySettings;
/** The resolved settings serialized for the Rust visibility control DTO. */
export declare function visibilityToControlPayload(settings: VisibilitySettings): Record<string, boolean>;
/** 预设 schema（Rust picker 单选集合）。 */
export declare const DisplayPresetSchema: z<"debug" | "default" | "verbose" | "custom", "debug" | "default" | "verbose" | "custom", "plain">;
/** display 段 schema（`Config` 组合根复用；volatile 修饰在组合根加）。 */
export declare const DisplaySectionSchema: z<Schemastery.ObjectS<NoInfer<{
    preset: z<"debug" | "default" | "verbose" | "custom", "debug" | "default" | "verbose" | "custom", "plain">;
    items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    overrides: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
}>>, Schemastery.ObjectT<NoInfer<{
    preset: z<"debug" | "default" | "verbose" | "custom", "debug" | "default" | "verbose" | "custom", "plain">;
    items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    overrides: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
}>>, "plain">;
/** status 段 schema（同上）。 */
export declare const StatusSectionSchema: z<Schemastery.ObjectS<NoInfer<{
    items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
}>>, Schemastery.ObjectT<NoInfer<{
    items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
}>>, "plain">;
/** language 设置值 schema（`system|zh|en`）。 */
export declare const LanguageSettingSchema: z<LanguageSetting, LanguageSetting, "plain">;
/**
 * 启动 screen mode 设置值。`fullscreen`/`minimal` 为
 * 固定首模式；`remember` 记住本进程内最后一次显式切换（会话内存语义，跨
 * 进程重启回落 fullscreen —— 避免每次显式切换都写配置文件的副作用，偏差
 * 记录在案）。
 */
export declare const STARTUP_MODE_OPTIONS: readonly ["fullscreen", "minimal", "remember"];
export type StartupModeSetting = (typeof STARTUP_MODE_OPTIONS)[number];
/** 启动模式层（某一层声明的值；后层只覆盖声明字段）。 */
export interface StartupModeLayer {
    startupMode?: StartupModeSetting;
}
/**
 * 把任意 startupMode 设置值收敛为层。非法值安全忽略
 * （层为空），绝不抛错。
 */
export declare function normalizeStartupModeSection(value: unknown): StartupModeLayer;
/**
 * 会话启动行为（（三））：`claim` = 启动时认领本 cwd
 * 里最久未用的空草稿（没有才新建），`new` = 每次启动强制新建一份草稿
 * （用户显式选择的旧行为）。该设置**只影响下一次启动**——本进程的会话在
 * 解析时已经存在。
 */
export declare const SESSION_STARTUP_OPTIONS: readonly ["claim", "new"];
export type SessionStartupSetting = (typeof SESSION_STARTUP_OPTIONS)[number];
/** startupMode 设置值 schema（`fullscreen|minimal|remember`）。 */
export declare const StartupModeSettingSchema: z<"fullscreen" | "minimal" | "remember", "fullscreen" | "minimal" | "remember", "plain">;
/** sessionStartup 设置值 schema（`claim|new`）。 */
export declare const SessionStartupSettingSchema: z<"claim" | "new", "claim" | "new", "plain">;
/**
 * （job-output notifications）：后台任务输出通知的节流档。
 * `off` 整体关闭通知；`1s|3s|10s` 把密集的 `output` 推送按窗口合并成一个
 * `job_output` 控制事件（默认 `1s`）。`settled` 终态永远立即冲刷，不受窗口
 * 拖延。呈现策略在插件侧，Rust 只渲染。
 */
export declare const JOB_OUTPUT_THROTTLE_OPTIONS: readonly ["off", "1s", "3s", "10s"];
export type JobOutputThrottleSetting = (typeof JOB_OUTPUT_THROTTLE_OPTIONS)[number];
/** jobOutputThrottle 设置值 schema（`off|1s|3s|10s`）。 */
export declare const JobOutputThrottleSettingSchema: z<"off" | "1s" | "3s" | "10s", "off" | "1s" | "3s" | "10s", "plain">;
/** jobOutputThrottle 层（某一层声明的值；后层只覆盖声明字段）。 */
export interface JobOutputThrottleLayer {
    jobOutputThrottle?: JobOutputThrottleSetting;
}
/** 把任意 jobOutputThrottle 设置值收敛为层。非法值安全忽略（层为空），绝不抛错。 */
export declare function normalizeJobOutputThrottleSection(value: unknown): JobOutputThrottleLayer;
/** 会话启动行为层（某一层声明的值；后层只覆盖声明字段）。 */
export interface SessionStartupLayer {
    sessionStartup?: SessionStartupSetting;
}
/**
 * 把任意 sessionStartup 设置值收敛为层。非法值安全忽略（层为空），绝不抛错。
 */
export declare function normalizeSessionStartupSection(value: unknown): SessionStartupLayer;
/**
 * `dsh-build` 设置面整体 schema：legacy flat `show*` 键（Phase 1 兼容）+
 * `display`（preset + 条目开关）+ `status`（条目开关）+ language +
 * startupMode + sessionStartup。全部键可选 —— 旧文档（只有 flat show* 键）
 * 与空 section 均通过校验。
 *
 * 0.1.7-rc.2 起（旧 `settings.register` seam 移除）该 schema 不再单独注册为
 * settings namespace；它是组合根 `Config` 中 volatile 设置段的形状声明
 * （段 schema 单一来源：DisplaySectionSchema / StatusSectionSchema /
 * LanguageSettingSchema / StartupModeSettingSchema / SessionStartupSettingSchema）。
 */
export declare const SettingsNamespaceSchema: z<Schemastery.ObjectS<NoInfer<{
    showTool: z<boolean, boolean, "plain">;
    showThinking: z<boolean, boolean, "plain">;
    thinkingCollapsed: z<boolean, boolean, "plain">;
    showTurn: z<boolean, boolean, "plain">;
    showStep: z<boolean, boolean, "plain">;
    showTimeline: z<boolean, boolean, "plain">;
    display: z<Schemastery.ObjectS<NoInfer<{
        preset: z<"debug" | "default" | "verbose" | "custom", "debug" | "default" | "verbose" | "custom", "plain">;
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
        overrides: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>, Schemastery.ObjectT<NoInfer<{
        preset: z<"debug" | "default" | "verbose" | "custom", "debug" | "default" | "verbose" | "custom", "plain">;
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
        overrides: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>, "plain">;
    status: z<Schemastery.ObjectS<NoInfer<{
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>, Schemastery.ObjectT<NoInfer<{
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>, "plain">;
    language: z<LanguageSetting, LanguageSetting, "plain">;
    theme: z<"catppuccin" | "default-dark" | "gruvbox" | "nord" | "tokyo-night" | "solarized" | "terminal", "catppuccin" | "default-dark" | "gruvbox" | "nord" | "tokyo-night" | "solarized" | "terminal", "plain">;
    startupMode: z<"fullscreen" | "minimal" | "remember", "fullscreen" | "minimal" | "remember", "plain">;
    sessionStartup: z<"claim" | "new", "claim" | "new", "plain">;
    jobOutputThrottle: z<"off" | "1s" | "3s" | "10s", "off" | "1s" | "3s" | "10s", "plain">;
}>>, Schemastery.ObjectT<NoInfer<{
    showTool: z<boolean, boolean, "plain">;
    showThinking: z<boolean, boolean, "plain">;
    thinkingCollapsed: z<boolean, boolean, "plain">;
    showTurn: z<boolean, boolean, "plain">;
    showStep: z<boolean, boolean, "plain">;
    showTimeline: z<boolean, boolean, "plain">;
    display: z<Schemastery.ObjectS<NoInfer<{
        preset: z<"debug" | "default" | "verbose" | "custom", "debug" | "default" | "verbose" | "custom", "plain">;
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
        overrides: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>, Schemastery.ObjectT<NoInfer<{
        preset: z<"debug" | "default" | "verbose" | "custom", "debug" | "default" | "verbose" | "custom", "plain">;
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
        overrides: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>, "plain">;
    status: z<Schemastery.ObjectS<NoInfer<{
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>, Schemastery.ObjectT<NoInfer<{
        items: z<Schemastery.ObjectS<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, Schemastery.ObjectT<NoInfer<Record<string, z<boolean, boolean, "plain">>>>, "plain">;
    }>>, "plain">;
    language: z<LanguageSetting, LanguageSetting, "plain">;
    theme: z<"catppuccin" | "default-dark" | "gruvbox" | "nord" | "tokyo-night" | "solarized" | "terminal", "catppuccin" | "default-dark" | "gruvbox" | "nord" | "tokyo-night" | "solarized" | "terminal", "plain">;
    startupMode: z<"fullscreen" | "minimal" | "remember", "fullscreen" | "minimal" | "remember", "plain">;
    sessionStartup: z<"claim" | "new", "claim" | "new", "plain">;
    jobOutputThrottle: z<"off" | "1s" | "3s" | "10s", "off" | "1s" | "3s" | "10s", "plain">;
}>>, "plain">;
/** 把任意 display section 值（如 `{ preset, items }`）收敛为 DisplayLayer。 */
export declare function normalizeDisplaySection(value: unknown): DisplayLayer;
/** 把任意 status section 值（如 `{ items }`）收敛为 StatusLayer。 */
export declare function normalizeStatusSection(value: unknown): StatusLayer;
/**
 * Phase 1 legacy flat `show*` 键 → display items（契约映射）。只映射四个
 * display 条目；`thinkingCollapsed` 独立于 /display，保留在 flat 链。
 */
export declare function legacyVisibilityToDisplayItems(patch: VisibilityPatch): Partial<Record<DisplayItemId, boolean>>;
/**
 * 把 `dsh-build` namespace 的一个层值收敛为三个 patch：
 * - `displayPatch`：display 段（preset + items），其中 legacy flat 键已按
 *   契约并入 items（display.items 声明优先于 legacy flat）；
 * - `statusPatch`：status 段；
 * - `legacyVisibilityPatch`：flat show* 键（thinkingCollapsed 走此链）。
 */
export declare function normalizeSettingsScope(value: unknown): {
    displayPatch: DisplayLayer;
    statusPatch: StatusLayer;
    languagePatch: LanguageLayer;
    theme?: ThemeSetting;
    startupModePatch: StartupModeLayer;
    sessionStartupPatch: SessionStartupLayer;
    jobOutputThrottlePatch: JobOutputThrottleLayer;
    legacyVisibilityPatch: VisibilityPatch;
};
/**
 * 把任意 language 设置值（`system|zh|en`）收敛为 language 层。非法
 * 值安全忽略（层为空），绝不抛错。
 */
export declare function normalizeLanguageSection(value: unknown): LanguageLayer;
/**
 * Thinking 默认展开态（用户级 `/thinking on|off`）：
 * - `auto`：没有持久用户值时保持既有产品约定（流式展开、settle 自动收起）；
 * - `expanded`：`/thinking on`，新内容与已有内容展开；
 * - `collapsed`：`/thinking off`，新内容与已有内容收起（标题仍可见）。
 *
 * 不是 visibility 开关：`thinking` display item 仍拥有「显示/隐藏」语义。
 */
export type ThinkingDefault = 'auto' | 'expanded' | 'collapsed';
/** 持久用户值（legacy `thinkingCollapsed` bool）→ 三态默认。`true` = 收起。 */
export declare function thinkingDefaultFromUser(value: boolean | undefined): ThinkingDefault;
/** `display_config` 载荷（契约）：version 2 + preset + 完整 items +
 * minimal 映射（showTool/showThinking/showTurn/showStep）+ thinking 默认态。 */
export type DisplayConfigPayload = {
    version: 2;
    preset: DisplayPresetId;
    items: Record<DisplayItemId, boolean>;
    minimal: {
        showTool: boolean;
        showThinking: boolean;
        showTurn: boolean;
        showStep: boolean;
    };
    /**
     * 用户级 `/thinking` 默认态（`auto` = 无持久用户值，保持产品既有行为）。
     * `revision` 只在一次成功的 `/thinking on|off` 后前进；Rust 仅在 revision
     * 前进或 default 真正变化时重套已有节点的折叠态，普通设置保存/宿主通知
     * 重推的同值快照不会清除用户的手动 `e`/`Ctrl+E`。
     */
    thinking: {
        default: ThinkingDefault;
        revision: number;
    };
    /** effective Fullscreen turn-rail preference (same single snapshot). */
    timeline: {
        enabled: boolean;
    };
};
/** 构建 `display_config` 控制事件载荷。thinking 默认态独立于 /display。 */
export declare function buildDisplayConfigPayload(effective: DisplayEffective, thinkingDefault: ThinkingDefault, showTimeline?: boolean, thinkingRevision?: number): DisplayConfigPayload;
/** `status_config` 载荷（契约）：version 2 + 完整条目开关。 */
export type StatusConfigPayload = {
    version: 2;
    items: Record<StatusItemId, boolean>;
};
/** 构建 `status_config` 控制事件载荷。 */
export declare function buildStatusConfigPayload(items: Record<StatusItemId, boolean>): StatusConfigPayload;
