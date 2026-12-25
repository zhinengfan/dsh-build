/**
 * dsh-build — Phase 2 status catalog（/status 配置域）。
 *
 * 状态行条目 registry 为 22 个数据项和 3 个常驻反馈开关（activity / queueBadge /
 * queuedBubble），共 25 项；分组固定为 会话/进度/用量。
 *
 * 默认开合：额外 statusline 数据行默认关闭，
 * 因此 model / reasoningEffort / permissionSandbox 以及其余可选数据项默认
 * 都是 false。模型、推理强度与权限的基础信息常驻 composer 底边框，由 Rust
 * 从 status_snapshot 直接渲染，不依赖本目录；同名条目被用户显式开启后，才
 * 额外生成一条可选 statusline 行。运行/队列反馈不随额外数据行关闭：
 * activity 与 queueBadge 默认开，queuedBubble 默认关（Grok 无乐观气泡；
 * 队列反馈仍由 dock 行/chip/Minimal 队列摘要保留）。
 * TS 侧只负责数据段默认开合，信息行与三反馈的渲染归 Rust。
 * /status 与 /display 完全独立，共用
 * session/project/user 三层 scope，但与 display 互不共享条目。
 */
import type { StatusLayer } from './scopes.js';
/** 状态行条目 id（固定契约；Rust 端只消费 id 字符串）。 */
export type StatusItemId = 'workdir' | 'gitBranch' | 'worktree' | 'gitDirty' | 'model' | 'provider' | 'reasoningEffort' | 'agentPreset' | 'permissionSandbox' | 'sessionNameId' | 'context' | 'turns' | 'steps' | 'turnElapsed' | 'runningTasks' | 'llmTime' | 'toolTime' | 'avgTTFT' | 'tokPerSec' | 'cacheHit' | 'inputTokens' | 'outputTokens' | 'deepseekBalance' | 'activity' | 'queueBadge';
/** 目录条目：id + 中文 label。 */
export interface StatusCatalogItem {
    id: StatusItemId;
    label: string;
    labelEn: string;
}
/** 目录分组（status_picker 的多选分组； 契约固定三组）。 */
export interface StatusCatalogGroup {
    id: string;
    label: string;
    labelEn: string;
    items: StatusCatalogItem[];
}
/** 状态目录分组（顺序即 picker 展示顺序）。 */
export declare const STATUS_CATALOG_GROUPS: readonly StatusCatalogGroup[];
/** 展平后的全部条目，供 schema 使用。 */
export declare const STATUS_CATALOG: readonly StatusCatalogItem[];
/** 全部条目 id（目录顺序）。 */
export declare const ALL_STATUS_ITEM_IDS: readonly StatusItemId[];
/**
 * 未设置任何层时的默认开合：额外 statusline 数据行默认关闭，
 * 包括 model / reasoningEffort / permissionSandbox —— 它们的基础信息常驻
 * composer 底边框，不依赖本目录；用户仍在 /statusline 勾选后可把对应
 * 信息额外放进可选 statusline。三个常驻反馈开关沿用
 * Grok 形态默认 activity/queueBadge 开、queuedBubble 关。
 */
export declare const STATUS_DEFAULTS: Record<StatusItemId, boolean>;
/**
 * 按 precedence 解析 effective 状态行条目：schema defaults（= STATUS_DEFAULTS）
 * < composition base（空，Config 无 status 键）< user < project < session。
 * 后层只覆盖声明字段。
 */
export declare function resolveStatusEffective(layers: readonly StatusLayer[]): Record<StatusItemId, boolean>;
