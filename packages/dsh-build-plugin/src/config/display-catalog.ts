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
export type DisplayItemId =
  | 'user'
  | 'assistant'
  | 'thinking'
  | 'tools'
  | 'mergeTools'
  | 'turnBoundary'
  | 'stepBoundary'
  | 'turnTiming'
  | 'toolTiming'
  | 'turnUsage'
  | 'messageClock'
  | 'contextInjection'
  | 'compaction'
  | 'requestRoute'
  | 'sessionLifecycle'
  | 'unknownFallback'
  | 'notifications'
  | 'copyOnSelect';

/** 显示预设 id（/display picker 的单选集合）。 */
export type DisplayPresetId = 'default' | 'verbose' | 'debug' | 'custom';

/** 恒开且锁定的条目（不可关闭，多选时显示为 checked + locked）。 */
export const LOCKED_DISPLAY_ITEM_IDS: readonly DisplayItemId[] = [
  'user',
  'assistant',
  'compaction',
];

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
export const DISPLAY_CATALOG_GROUPS: readonly DisplayCatalogGroup[] = [
  {
    id: 'core',
    label: '核心',
    labelEn: 'Core',
    items: [
      { id: 'user', label: '用户消息', labelEn: 'User messages', locked: true },
      { id: 'assistant', label: '助手消息', labelEn: 'Assistant messages', locked: true },
    ],
  },
  {
    id: 'content',
    label: '内容',
    labelEn: 'Content',
    items: [
      { id: 'thinking', label: '思考', labelEn: 'Thinking' },
      { id: 'tools', label: '工具调用', labelEn: 'Tool calls' },
      { id: 'mergeTools', label: '合并连续工具调用', labelEn: 'Group consecutive tool calls' },
      { id: 'contextInjection', label: '上下文注入', labelEn: 'Added context' },
    ],
  },
  {
    id: 'structure',
    label: '时间线',
    labelEn: 'Timeline',
    items: [
      { id: 'turnBoundary', label: '回合完成提示', labelEn: 'Turn markers' },
      { id: 'stepBoundary', label: '步骤分隔', labelEn: 'Step separators' },
      { id: 'turnTiming', label: '回合完成信息', labelEn: 'Turn completion details' },
      { id: 'toolTiming', label: '工具计时', labelEn: 'Tool timing' },
      { id: 'turnUsage', label: '轮次 Token 用量', labelEn: 'Tokens per turn' },
      { id: 'messageClock', label: '消息时钟', labelEn: 'Message timestamps' },
    ],
  },
  {
    id: 'metadata',
    label: '元数据',
    labelEn: 'Metadata',
    items: [
      { id: 'compaction', label: '压缩标记', labelEn: 'Compaction markers', locked: true },
      { id: 'requestRoute', label: '请求/路由元数据', labelEn: 'Request and routing details' },
      { id: 'sessionLifecycle', label: '会话生命周期', labelEn: 'Session events' },
    ],
  },
  {
    id: 'environment',
    label: '环境',
    labelEn: 'Terminal',
    items: [
      // 失焦通知（OSC 9 + BEL + 终端标题）。Grok
      // `[ui.notifications]` 默认开对齐——出厂默认开，用户可在 /display 关。
      { id: 'copyOnSelect', label: '选中后自动复制', labelEn: 'Copy on select' },
      { id: 'notifications', label: '失焦通知与终端标题', labelEn: 'Unfocused alerts and terminal title' },
    ],
  },
  {
    id: 'fallback',
    label: '回退',
    labelEn: 'Other events',
    // unknown extensions are data worth retaining but not worth showing in
    // Default/Verbose; the item is configurable (Debug ON), never locked.
    items: [{ id: 'unknownFallback', label: '未知/插件事件回退', labelEn: 'Unknown and plugin events' }],
  },
];

/** 展平后的全部条目（含锁定标记），供 schema 与 picker 初始化使用。 */
export const DISPLAY_CATALOG: readonly DisplayCatalogItem[] = DISPLAY_CATALOG_GROUPS.flatMap(
  (group) => group.items,
);

/** 全部条目 id（目录顺序）。 */
export const ALL_DISPLAY_ITEM_IDS: readonly DisplayItemId[] = DISPLAY_CATALOG.map(
  (item) => item.id,
);

/**
 * 三个预设的非锁定条目映射（Phase 2 执行合同 §5 矩阵为准；锁定条目恒 true，
 * 不在此重复）。注意 Debug 与「全部 ✓」的唯一差别：mergeTools 按合同矩阵为
 * OFF（合并连续工具调用 = Default ON / Verbose OFF / Debug OFF）。
 */
export const DISPLAY_PRESETS: Record<
  Exclude<DisplayPresetId, 'custom'>,
  Partial<Record<DisplayItemId, boolean>>
> = {
  default: {
    thinking: true,
    tools: true,
    mergeTools: true,
    // 回合导航：回合组头「回合 N」默认可见 ——
    // rev 4②「看不出第几轮/无法快速定位」明确需求 + 边界可辨前提；
    // turn/end 侧闭合头仍由 Rust 折叠隐藏（完成标记承担终点呈现）。
    turnBoundary: true,
    stepBoundary: false,
    // 每轮完成信息：本轮可靠耗时、官方总用量与本地结束
    // 时间跟随对应 Worked（同一标记行，不新增常驻行），Fullscreen 与 Minimal
    // 默认一致显示；用户显式关闭 `turnTiming` 时三处一致退化为 plain Worked。
    // 此前默认关闭的 决定由该批准覆盖。每轮速度不在本项范围；每轮
    // 缓存命中率只在悬停/`e` 详情中、且官方聚合的两个缓存桶都齐全时出现。
    turnTiming: true,
    toolTiming: false,
    turnUsage: false,
    messageClock: false,
    // 普通注入/路由/未知扩展默认零行；标题生成、
    // 入队等内部活动只在 Debug。toolTiming 在 已接真实工具时长 facet
    // （Default 关、Verbose/Debug 开），这里只保留预设值。
    contextInjection: false,
    requestRoute: false,
    sessionLifecycle: false,
    unknownFallback: false,
    // 失焦通知默认开（Grok [ui.notifications] 对齐）。
    notifications: true,
    copyOnSelect: true,
  },
  verbose: {
    thinking: true,
    tools: true,
    mergeTools: false,
    turnBoundary: true,
    stepBoundary: true,
    turnTiming: true,
    toolTiming: true,
    turnUsage: true,
    messageClock: false,
    contextInjection: true,
    requestRoute: true,
    sessionLifecycle: false,
    unknownFallback: false,
    notifications: true,
    copyOnSelect: true,
  },
  debug: {
    thinking: true,
    tools: true,
    mergeTools: false,
    turnBoundary: true,
    stepBoundary: true,
    turnTiming: true,
    toolTiming: true,
    turnUsage: true,
    messageClock: true,
    contextInjection: true,
    requestRoute: true,
    sessionLifecycle: true,
    unknownFallback: true,
    notifications: true,
    copyOnSelect: true,
  },
};

/**
 * 返回一个预设的完整 items 映射（锁定条目恒 true；custom 无固定组合，返回
 * 空表，组合完全由保存的 items 快照定义）。
 */
export function displayPresetItems(preset: DisplayPresetId): Record<DisplayItemId, boolean> {
  if (preset === 'custom') {
    return {} as Record<DisplayItemId, boolean>;
  }
  const items = {} as Record<DisplayItemId, boolean>;
  for (const id of ALL_DISPLAY_ITEM_IDS) {
    items[id] = DISPLAY_PRESETS[preset][id] ?? false;
  }
  for (const id of LOCKED_DISPLAY_ITEM_IDS) {
    items[id] = true;
  }
  return items;
}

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
export function resolveDisplayEffective(layers: readonly DisplayLayer[]): DisplayEffective {
  let preset: DisplayPresetId = 'default';
  let items = displayPresetItems('default');
  for (const layer of layers) {
    if (layer.preset !== undefined && layer.preset !== 'custom') {
      preset = layer.preset;
      items = displayPresetItems(layer.preset);
    } else if (layer.preset === 'custom') {
      preset = 'custom';
    }
    // Legacy items attached to a named preset are inactive.
    const legacyItems = layer.preset === undefined || layer.preset === 'custom' ? layer.items : undefined;
    for (const id of ALL_DISPLAY_ITEM_IDS) {
      const value = layer.overrides?.[id] ?? legacyItems?.[id];
      if (typeof value === 'boolean') items[id] = value;
    }
    if (layer.overrides !== undefined && Object.keys(layer.overrides).length > 0) preset = 'custom';
  }
  for (const id of LOCKED_DISPLAY_ITEM_IDS) {
    items[id] = true;
  }
  return { preset, items };
}

/** Minimal 渲染映射（契约）：showTool=tools、showThinking=thinking、
 * showTurn=turnBoundary、showStep=stepBoundary。thinking 默认展开态独立于
 * /display，由 `display_config.thinking.default` 提供。 */
export function displayToMinimalMapping(items: Record<DisplayItemId, boolean>): {
  showTool: boolean;
  showThinking: boolean;
  showTurn: boolean;
  showStep: boolean;
} {
  return {
    showTool: items.tools,
    showThinking: items.thinking,
    showTurn: items.turnBoundary,
    showStep: items.stepBoundary,
  };
}
