/**
 * dsh-build — Phase 2 display catalog（/display 配置域）。
 *
 * 显示条目、分组、锁定集与三个预设组合。条目 id 与 主会话固定契约严格
 * 一致（TS 与 Rust 两端并行开发的接口基准）：`user/assistant/compaction`
 * 恒开且锁定； `unknownFallback` 可配置、只在 Debug 默认开。预设
 * `default|verbose|debug` 只声明非锁定条目，`custom` 由完整 items 快照定义。
 *
 * 层解析（precedence）：schema defaults < composition base < user < project <
 * session。一个层可声明 `preset`（保存预设名）与/或 `items`（custom 保存完整
 * 快照）。层内同时声明非 custom preset 时，该层 items 被忽略 —— 这是
 * `ctx.settings.update` 深合并无法删除陈旧 items 的妥协（选 preset 只保存
 * preset 名后，旧 custom 快照仍留在 user section），保证 effective 与所选
 * preset 组合严格一致；custom 组合完全由 items 快照决定。
 */
import type { DisplayLayer } from './scopes.js';
/** 显示条目 id（固定契约；Rust 端只消费 id 字符串，不做穷尽枚举）。 */
export type DisplayItemId = 'user' | 'assistant' | 'thinking' | 'tools' | 'mergeTools' | 'turnBoundary' | 'stepBoundary' | 'turnTiming' | 'toolTiming' | 'turnUsage' | 'messageClock' | 'contextInjection' | 'compaction' | 'requestRoute' | 'sessionLifecycle' | 'unknownFallback' | 'notifications' | 'copyOnSelect';
/** 显示预设 id（/display picker 的单选集合）。 */
export type DisplayPresetId = 'default' | 'verbose' | 'debug' | 'custom';
/** 恒开且锁定的条目（不可关闭，多选时显示为 checked + locked）。 */
export declare const LOCKED_DISPLAY_ITEM_IDS: readonly DisplayItemId[];
/** 目录条目：id + 中文 label + 是否锁定。 */
export interface DisplayCatalogItem {
    id: DisplayItemId;
    label: string;
    labelEn: string;
    locked?: boolean;
}
/** 目录分组（display_picker 的 custom 多选分组；结构由 dsh-build 定义）。 */
export interface DisplayCatalogGroup {
    id: string;
    label: string;
    labelEn: string;
    items: DisplayCatalogItem[];
}
/** 显示目录分组（顺序即 picker 展示顺序）。 */
export declare const DISPLAY_CATALOG_GROUPS: readonly DisplayCatalogGroup[];
/** 展平后的全部条目（含锁定标记），供 schema 与 picker 初始化使用。 */
export declare const DISPLAY_CATALOG: readonly DisplayCatalogItem[];
/** 全部条目 id（目录顺序）。 */
export declare const ALL_DISPLAY_ITEM_IDS: readonly DisplayItemId[];
/**
 * 三个预设的非锁定条目映射（Phase 2 执行合同 §5 矩阵为准；锁定条目恒 true，
 * 不在此重复）。注意 Debug 与「全部 ✓」的唯一差别：mergeTools 按合同矩阵为
 * OFF（合并连续工具调用 = Default ON / Verbose OFF / Debug OFF）。
 */
export declare const DISPLAY_PRESETS: Record<Exclude<DisplayPresetId, 'custom'>, Partial<Record<DisplayItemId, boolean>>>;
/**
 * 返回一个预设的完整 items 映射（锁定条目恒 true；custom 无固定组合，返回
 * 空表，组合完全由保存的 items 快照定义）。
 */
export declare function displayPresetItems(preset: DisplayPresetId): Record<DisplayItemId, boolean>;
/** 解析后的 effective 显示配置（display_config 数据源）。 */
export interface DisplayEffective {
    preset: DisplayPresetId;
    items: Record<DisplayItemId, boolean>;
}
/**
 * 按 precedence 解析 effective 显示配置：schema defaults（= default preset）
 * < composition base < user < project < session。后层只覆盖声明字段。
 *
 * 规则：
 * - 层声明非 custom preset → 整个组合重置为该 preset 的规范 items（层内
 *   items 被忽略，见文件头注释）；
 * - 层声明 custom → 组合完全由层内 items 快照覆盖；
 * - 层只声明 items → 逐键覆盖；
 * - 锁定条目恒 true（收尾强制）。
 */
export declare function resolveDisplayEffective(layers: readonly DisplayLayer[]): DisplayEffective;
/** Minimal 渲染映射（契约）：showTool=tools、showThinking=thinking、
 * showTurn=turnBoundary、showStep=stepBoundary。thinking 默认展开态独立于
 * /display，由 `display_config.thinking.default` 提供。 */
export declare function displayToMinimalMapping(items: Record<DisplayItemId, boolean>): {
    showTool: boolean;
    showThinking: boolean;
    showTurn: boolean;
    showStep: boolean;
};
