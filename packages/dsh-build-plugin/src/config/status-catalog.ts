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
export type StatusItemId =
  | 'workdir'
  | 'gitBranch'
  | 'worktree'
  | 'gitDirty'
  | 'model'
  | 'provider'
  | 'reasoningEffort'
  | 'agentPreset'
  | 'permissionSandbox'
  | 'sessionNameId'
  | 'context'
  | 'turns'
  | 'steps'
  | 'turnElapsed'
  | 'runningTasks'
  | 'llmTime'
  | 'toolTime'
  | 'avgTTFT'
  | 'tokPerSec'
  | 'cacheHit'
  | 'inputTokens'
  | 'outputTokens'
  | 'deepseekBalance'
  // 原先写死的常驻反馈（非 status 数据行）。
  | 'activity'
  | 'queueBadge';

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
export const STATUS_CATALOG_GROUPS: readonly StatusCatalogGroup[] = [
  {
    id: 'session',
    label: '会话',
    labelEn: 'Session',
    items: [
      { id: 'workdir', label: '工作目录', labelEn: 'Working directory' },
      { id: 'gitBranch', label: 'Git 分支', labelEn: 'Git branch' },
      { id: 'worktree', label: '工作区', labelEn: 'Worktree' },
      { id: 'gitDirty', label: 'Git 脏状态', labelEn: 'Uncommitted changes' },
      { id: 'model', label: '模型', labelEn: 'Model' },
      { id: 'provider', label: '提供商', labelEn: 'Provider' },
      { id: 'reasoningEffort', label: '推理强度', labelEn: 'Thinking depth' },
      { id: 'permissionSandbox', label: '权限沙箱', labelEn: 'Sandbox permissions' },
      { id: 'agentPreset', label: 'Agent 预设', labelEn: 'Agent preset' },
      { id: 'sessionNameId', label: '会话名/ID', labelEn: 'Session name and ID' },
    ],
  },
  {
    id: 'progress',
    label: '进度',
    labelEn: 'Progress',
    items: [
      { id: 'turns', label: '轮数', labelEn: 'Turns' },
      { id: 'steps', label: '步数', labelEn: 'Steps' },
      { id: 'turnElapsed', label: '当前轮耗时', labelEn: 'Current turn duration' },
      { id: 'runningTasks', label: '运行中任务', labelEn: 'Running tasks' },
      { id: 'llmTime', label: 'LLM 时间', labelEn: 'Model time' },
      { id: 'toolTime', label: '工具调用时间', labelEn: 'Tool time' },
      { id: 'avgTTFT', label: '平均首 Token 延迟', labelEn: 'Average time to first token' },
      { id: 'tokPerSec', label: '吞吐（tok/s）', labelEn: 'Tokens per second' },
      // 常驻反馈开关。默认不是数据行，但同目录/同 scope 保存。
      { id: 'activity', label: '运行状态与计时', labelEn: 'Run status and timer' },
      { id: 'queueBadge', label: '排队条数', labelEn: 'Queued message count' },
    ],
  },
  {
    id: 'usage',
    label: '用量',
    labelEn: 'Usage',
    items: [
      { id: 'context', label: '上下文', labelEn: 'Context' },
      { id: 'cacheHit', label: '缓存命中', labelEn: 'Cache hits' },
      { id: 'inputTokens', label: '输入 Token', labelEn: 'Input tokens' },
      { id: 'outputTokens', label: '输出 Token', labelEn: 'Output tokens' },
      { id: 'deepseekBalance', label: 'DeepSeek 账号余额', labelEn: 'DeepSeek account balance' },
    ],
  },
];

/** 展平后的全部条目，供 schema 使用。 */
export const STATUS_CATALOG: readonly StatusCatalogItem[] = STATUS_CATALOG_GROUPS.flatMap(
  (group) => group.items,
);

/** 全部条目 id（目录顺序）。 */
export const ALL_STATUS_ITEM_IDS: readonly StatusItemId[] = STATUS_CATALOG.map(
  (item) => item.id,
);

/**
 * 未设置任何层时的默认开合：额外 statusline 数据行默认关闭，
 * 包括 model / reasoningEffort / permissionSandbox —— 它们的基础信息常驻
 * composer 底边框，不依赖本目录；用户仍在 /statusline 勾选后可把对应
 * 信息额外放进可选 statusline。三个常驻反馈开关沿用
 * Grok 形态默认 activity/queueBadge 开、queuedBubble 关。
 */
export const STATUS_DEFAULTS: Record<StatusItemId, boolean> = {
  workdir: false,
  gitBranch: false,
  worktree: false,
  gitDirty: false,
  model: false,
  provider: false,
  reasoningEffort: false,
  permissionSandbox: false,
  agentPreset: false,
  sessionNameId: false,
  turns: false,
  steps: false,
  // 额外 statusline 默认关闭，避免它在
  // composer 下方再起一行重复信息。输入框边框上的模型/推理强度/权限旗标
  // 常驻且独立于本目录；用户显式勾选 model / reasoningEffort /
  // permissionSandbox 才把它们额外放进可选 statusline。运行、错误与审批
  // 反馈走各自的常驻通道，不依赖这几个条目。
  turnElapsed: false,
  runningTasks: false,
  llmTime: false,
  toolTime: false,
  avgTTFT: false,
  tokPerSec: false,
  context: false,
  cacheHit: false,
  inputTokens: false,
  outputTokens: false,
  deepseekBalance: false,
  // （追补）：三项写死反馈补进目录。默认
  // 对齐已批 Grok 形态——活动标签与 held>0 的 `· 队列 N` 徽标默认开，Grok
  // 无「已入队」乐观气泡故默认关；队列 dock/计数/Minimal 队列摘要仍是常驻
  // 反馈（不藏运行/队列反馈），custom 可随时打开气泡。
  activity: true,
  queueBadge: true,
};

/**
 * 按 precedence 解析 effective 状态行条目：schema defaults（= STATUS_DEFAULTS）
 * < composition base（空，Config 无 status 键）< user < project < session。
 * 后层只覆盖声明字段。
 */
export function resolveStatusEffective(layers: readonly StatusLayer[]): Record<StatusItemId, boolean> {
  const items = { ...STATUS_DEFAULTS } as Record<StatusItemId, boolean>;
  for (const layer of layers) {
    if (layer.items === undefined) continue;
    for (const id of ALL_STATUS_ITEM_IDS) {
      const value = layer.items[id];
      if (typeof value === 'boolean') items[id] = value;
    }
  }
  return items;
}
