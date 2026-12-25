import { ThemeSettingSchema, normalizeThemeSetting, type ThemeSetting } from "./theme.js";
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
import {
  ALL_DISPLAY_ITEM_IDS,
  displayToMinimalMapping,
} from './display-catalog.js';
import type { DisplayEffective, DisplayItemId, DisplayPresetId } from './display-catalog.js';
import { ALL_STATUS_ITEM_IDS } from './status-catalog.js';
import type { StatusItemId } from './status-catalog.js';
import type { DisplayLayer, LanguageLayer, StatusLayer } from './scopes.js';
import { LANGUAGE_OPTIONS } from './language.js';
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
export const VISIBILITY_DEFAULTS: VisibilitySettings = {
  showTool: true,
  showThinking: true,
  thinkingCollapsed: true,
  showTurn: false,
  showStep: false,
  showTimeline: false,
};

/** Every known visibility key (for layer normalization). */
const VISIBILITY_KEYS: ReadonlyArray<keyof VisibilitySettings> = [
  'showTool',
  'showThinking',
  'thinkingCollapsed',
  'showTurn',
  'showStep',
  'showTimeline',
];

/**
 * Patch schema WITHOUT defaults: each layer may declare any subset of the
 * keys, and only declared keys override lower layers. Used both for the
 * `ctx.settings` namespace registration and for validating each overlay.
 */
export const VisibilityPatchSchema = z.object({
  showTool: z.boolean(),
  showThinking: z.boolean(),
  thinkingCollapsed: z.boolean(),
  showTurn: z.boolean(),
  showStep: z.boolean(),
  showTimeline: z.boolean(),
});

/** One layer's declared visibility fields (unknown until validated). */
export type VisibilityPatch = Partial<VisibilitySettings>;

/** Pick only known boolean keys from an untrusted layer value (never throws). */
export function normalizeVisibilityPatch(value: unknown): VisibilityPatch {
  if (value === null || typeof value !== 'object') return {};
  const src = value as Record<string, unknown>;
  const out: VisibilityPatch = {};
  for (const key of VISIBILITY_KEYS) {
    const v = src[key];
    if (typeof v === 'boolean') out[key] = v;
  }
  return out;
}

/**
 * layering: schema defaults < composition base < global settings
 * (official `ctx.settings`) < workspace overlay < session overlay. Later
 * layers override ONLY the fields they declare.
 */
export function resolveVisibilitySettings(
  base: VisibilityPatch,
  global: VisibilityPatch,
  workspace: VisibilityPatch,
  session: VisibilityPatch,
): VisibilitySettings {
  return {
    ...VISIBILITY_DEFAULTS,
    ...base,
    ...global,
    ...workspace,
    ...session,
  };
}

/** The resolved settings serialized for the Rust visibility control DTO. */
export function visibilityToControlPayload(settings: VisibilitySettings): Record<string, boolean> {
  return {
    showTool: settings.showTool,
    showThinking: settings.showThinking,
    thinkingCollapsed: settings.thinkingCollapsed,
    showTurn: settings.showTurn,
    showStep: settings.showStep,
    showTimeline: settings.showTimeline,
  };
}

// Phase 2：display/status 段 + namespace 整体 schema

/** 预设 schema（Rust picker 单选集合）。 */
export const DisplayPresetSchema = z.union([
  z.const('default'),
  z.const('verbose'),
  z.const('debug'),
  z.const('custom'),
]);

const displayItemsShape: Record<string, ReturnType<typeof z.boolean>> = {};
for (const id of ALL_DISPLAY_ITEM_IDS) {
  displayItemsShape[id] = z.boolean();
}

const statusItemsShape: Record<string, ReturnType<typeof z.boolean>> = {};
for (const id of ALL_STATUS_ITEM_IDS) {
  statusItemsShape[id] = z.boolean();
}

/** display 段 schema（`Config` 组合根复用；volatile 修饰在组合根加）。 */
export const DisplaySectionSchema = z.object({
  preset: DisplayPresetSchema,
  items: z.object(displayItemsShape),
  overrides: z.object(displayItemsShape),
});

/** status 段 schema（同上）。 */
export const StatusSectionSchema = z.object({
  items: z.object(statusItemsShape),
});

/** language 设置值 schema（`system|zh|en`）。 */
export const LanguageSettingSchema = z.union(
  LANGUAGE_OPTIONS.map((value) => z.const(value)),
);

/**
 * 启动 screen mode 设置值。`fullscreen`/`minimal` 为
 * 固定首模式；`remember` 记住本进程内最后一次显式切换（会话内存语义，跨
 * 进程重启回落 fullscreen —— 避免每次显式切换都写配置文件的副作用，偏差
 * 记录在案）。
 */
export const STARTUP_MODE_OPTIONS = ['fullscreen', 'minimal', 'remember'] as const;

export type StartupModeSetting = (typeof STARTUP_MODE_OPTIONS)[number];

/** 启动模式层（某一层声明的值；后层只覆盖声明字段）。 */
export interface StartupModeLayer {
  startupMode?: StartupModeSetting;
}

/**
 * 把任意 startupMode 设置值收敛为层。非法值安全忽略
 * （层为空），绝不抛错。
 */
export function normalizeStartupModeSection(value: unknown): StartupModeLayer {
  if (typeof value === 'string' && (STARTUP_MODE_OPTIONS as readonly string[]).includes(value)) {
    return { startupMode: value as StartupModeSetting };
  }
  return {};
}

/**
 * 会话启动行为（（三））：`claim` = 启动时认领本 cwd
 * 里最久未用的空草稿（没有才新建），`new` = 每次启动强制新建一份草稿
 * （用户显式选择的旧行为）。该设置**只影响下一次启动**——本进程的会话在
 * 解析时已经存在。
 */
export const SESSION_STARTUP_OPTIONS = ['claim', 'new'] as const;

export type SessionStartupSetting = (typeof SESSION_STARTUP_OPTIONS)[number];

/** startupMode 设置值 schema（`fullscreen|minimal|remember`）。 */
export const StartupModeSettingSchema = z.union(
  STARTUP_MODE_OPTIONS.map((value) => z.const(value)),
);

/** sessionStartup 设置值 schema（`claim|new`）。 */
export const SessionStartupSettingSchema = z.union(
  SESSION_STARTUP_OPTIONS.map((value) => z.const(value)),
);

/**
 * （job-output notifications）：后台任务输出通知的节流档。
 * `off` 整体关闭通知；`1s|3s|10s` 把密集的 `output` 推送按窗口合并成一个
 * `job_output` 控制事件（默认 `1s`）。`settled` 终态永远立即冲刷，不受窗口
 * 拖延。呈现策略在插件侧，Rust 只渲染。
 */
export const JOB_OUTPUT_THROTTLE_OPTIONS = ['off', '1s', '3s', '10s'] as const;

export type JobOutputThrottleSetting = (typeof JOB_OUTPUT_THROTTLE_OPTIONS)[number];

/** jobOutputThrottle 设置值 schema（`off|1s|3s|10s`）。 */
export const JobOutputThrottleSettingSchema = z.union(
  JOB_OUTPUT_THROTTLE_OPTIONS.map((value) => z.const(value)),
);

/** jobOutputThrottle 层（某一层声明的值；后层只覆盖声明字段）。 */
export interface JobOutputThrottleLayer {
  jobOutputThrottle?: JobOutputThrottleSetting;
}

/** 把任意 jobOutputThrottle 设置值收敛为层。非法值安全忽略（层为空），绝不抛错。 */
export function normalizeJobOutputThrottleSection(value: unknown): JobOutputThrottleLayer {
  if (
    typeof value === 'string' &&
    (JOB_OUTPUT_THROTTLE_OPTIONS as readonly string[]).includes(value)
  ) {
    return { jobOutputThrottle: value as JobOutputThrottleSetting };
  }
  return {};
}

/** 会话启动行为层（某一层声明的值；后层只覆盖声明字段）。 */
export interface SessionStartupLayer {
  sessionStartup?: SessionStartupSetting;
}

/**
 * 把任意 sessionStartup 设置值收敛为层。非法值安全忽略（层为空），绝不抛错。
 */
export function normalizeSessionStartupSection(value: unknown): SessionStartupLayer {
  if (typeof value === 'string' && (SESSION_STARTUP_OPTIONS as readonly string[]).includes(value)) {
    return { sessionStartup: value as SessionStartupSetting };
  }
  return {};
}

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
export const SettingsNamespaceSchema = z.object({
  showTool: z.boolean(),
  showThinking: z.boolean(),
  thinkingCollapsed: z.boolean(),
  showTurn: z.boolean(),
  showStep: z.boolean(),
  showTimeline: z.boolean(),
  display: DisplaySectionSchema,
  status: StatusSectionSchema,
  // 界面语言（跟随系统 / 中文 / English）。`system` 不落盘具体
  // locale —— 推送给 Rust 的 locale 由 effective language 解析而来
  // （status_snapshot.values.locale，单一事实源仍是本设置项）。
  language: LanguageSettingSchema,
  theme: ThemeSettingSchema,
  // 启动 screen mode（fullscreen/minimal/remember）。
  startupMode: StartupModeSettingSchema,
  // 会话启动行为（claim/new）。user 层在 **agent
  // 创建之前** 就被读取（bootstrap 的创建前解析器），因此该键不能等到
  // enterChat 才注册 namespace（见 index.ts 的 bootstrap）。
  sessionStartup: SessionStartupSettingSchema,
  // 后台任务输出通知节流（off|1s|3s|10s，默认 1s）。
  jobOutputThrottle: JobOutputThrottleSettingSchema,
});

/** 把任意 display section 值（如 `{ preset, items }`）收敛为 DisplayLayer。 */
export function normalizeDisplaySection(value: unknown): DisplayLayer {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return {};
  const src = value as Record<string, unknown>;
  const layer: DisplayLayer = {};
  const preset = src.preset;
  if (
    typeof preset === 'string' &&
    (preset === 'default' || preset === 'verbose' || preset === 'debug' || preset === 'custom')
  ) {
    layer.preset = preset;
  }
  for (const field of ['items', 'overrides'] as const) {
    const items = src[field];
    if (items === null || typeof items !== 'object' || Array.isArray(items)) continue;
    const itemSrc = items as Record<string, unknown>;
    const declared: Partial<Record<DisplayItemId, boolean>> = {};
    for (const id of ALL_DISPLAY_ITEM_IDS) {
      const value = itemSrc[id];
      if (typeof value === 'boolean') declared[id] = value;
    }
    if (Object.keys(declared).length > 0) layer[field] = declared;
  }
  return layer;
}

/** 把任意 status section 值（如 `{ items }`）收敛为 StatusLayer。 */
export function normalizeStatusSection(value: unknown): StatusLayer {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) return {};
  const src = value as Record<string, unknown>;
  const items = src.items;
  if (items === null || typeof items !== 'object' || Array.isArray(items)) return {};
  const itemSrc = items as Record<string, unknown>;
  const declared: Partial<Record<StatusItemId, boolean>> = {};
  for (const id of ALL_STATUS_ITEM_IDS) {
    const v = itemSrc[id];
    if (typeof v === 'boolean') declared[id] = v;
  }
  if (Object.keys(declared).length === 0) return {};
  return { items: declared };
}

/**
 * Phase 1 legacy flat `show*` 键 → display items（契约映射）。只映射四个
 * display 条目；`thinkingCollapsed` 独立于 /display，保留在 flat 链。
 */
export function legacyVisibilityToDisplayItems(
  patch: VisibilityPatch,
): Partial<Record<DisplayItemId, boolean>> {
  const items: Partial<Record<DisplayItemId, boolean>> = {};
  if (typeof patch.showTool === 'boolean') items.tools = patch.showTool;
  if (typeof patch.showThinking === 'boolean') items.thinking = patch.showThinking;
  if (typeof patch.showTurn === 'boolean') items.turnBoundary = patch.showTurn;
  if (typeof patch.showStep === 'boolean') items.stepBoundary = patch.showStep;
  return items;
}

/**
 * 把 `dsh-build` namespace 的一个层值收敛为三个 patch：
 * - `displayPatch`：display 段（preset + items），其中 legacy flat 键已按
 *   契约并入 items（display.items 声明优先于 legacy flat）；
 * - `statusPatch`：status 段；
 * - `legacyVisibilityPatch`：flat show* 键（thinkingCollapsed 走此链）。
 */
export function normalizeSettingsScope(value: unknown): {
  displayPatch: DisplayLayer;
  statusPatch: StatusLayer;
  languagePatch: LanguageLayer;
  theme?: ThemeSetting;
  startupModePatch: StartupModeLayer;
  sessionStartupPatch: SessionStartupLayer;
  jobOutputThrottlePatch: JobOutputThrottleLayer;
  legacyVisibilityPatch: VisibilityPatch;
} {
  if (value === null || typeof value !== 'object' || Array.isArray(value)) {
    return {
      displayPatch: {},
      statusPatch: {},
      languagePatch: {},
      startupModePatch: {},
      sessionStartupPatch: {},
      jobOutputThrottlePatch: {},
      legacyVisibilityPatch: {},
    };
  }
  const legacyVisibilityPatch = normalizeVisibilityPatch(value);
  const displayPatch = normalizeDisplaySection((value as Record<string, unknown>).display);
  // legacy flat 键并入 display items（display.items 优先）。
  const mergedItems: Partial<Record<DisplayItemId, boolean>> = {
    ...legacyVisibilityToDisplayItems(legacyVisibilityPatch),
    ...displayPatch.items,
  };
  const displayLayer: DisplayLayer = { ...displayPatch };
  if (Object.keys(mergedItems).length > 0) displayLayer.items = mergedItems;
  return {
    displayPatch: displayLayer,
    statusPatch: normalizeStatusSection((value as Record<string, unknown>).status),
    theme: normalizeThemeSetting((value as Record<string, unknown>).theme),
    languagePatch: normalizeLanguageSection((value as Record<string, unknown>).language),
    startupModePatch: normalizeStartupModeSection((value as Record<string, unknown>).startupMode),
    sessionStartupPatch: normalizeSessionStartupSection(
      (value as Record<string, unknown>).sessionStartup,
    ),
    jobOutputThrottlePatch: normalizeJobOutputThrottleSection(
      (value as Record<string, unknown>).jobOutputThrottle,
    ),
    legacyVisibilityPatch,
  };
}

/**
 * 把任意 language 设置值（`system|zh|en`）收敛为 language 层。非法
 * 值安全忽略（层为空），绝不抛错。
 */
export function normalizeLanguageSection(value: unknown): LanguageLayer {
  if (
    typeof value === 'string' &&
    (LANGUAGE_OPTIONS as readonly string[]).includes(value)
  ) {
    return { language: value as LanguageSetting };
  }
  return {};
}

// Rust 控制事件载荷构建（display_config / status_config, version: 2）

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
export function thinkingDefaultFromUser(value: boolean | undefined): ThinkingDefault {
  if (value === undefined) return 'auto';
  return value ? 'collapsed' : 'expanded';
}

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
export function buildDisplayConfigPayload(
  effective: DisplayEffective,
  thinkingDefault: ThinkingDefault,
  showTimeline = false,
  thinkingRevision = 0,
): DisplayConfigPayload {
  return {
    version: 2,
    preset: effective.preset,
    items: effective.items,
    minimal: displayToMinimalMapping(effective.items),
    thinking: { default: thinkingDefault, revision: thinkingRevision },
    timeline: { enabled: showTimeline },
  };
}

/** `status_config` 载荷（契约）：version 2 + 完整条目开关。 */
export type StatusConfigPayload = {
  version: 2;
  items: Record<StatusItemId, boolean>;
};

/** 构建 `status_config` 控制事件载荷。 */
export function buildStatusConfigPayload(items: Record<StatusItemId, boolean>): StatusConfigPayload {
  return { version: 2, items };
}
