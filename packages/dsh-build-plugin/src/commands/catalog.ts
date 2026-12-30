import type { Agent } from '@deepseek-ai/dsh-agent';
import type { CommandInvocation } from '@deepseek-ai/dsh-commands';
import type { CommandDescriptor, CommandSubmitAttachment } from '@deepseek-ai/dsh-commands/types';
import type { PresentationEvent } from '../types.js';
import { t, uiLocale } from '../i18n.js';

/** install 与 dispose 共用**同一份**清单（漏删一项即泄漏
 * per-agent metadata）——收敛为单一模块常量（不含 permission/fork：它们是
 * submitBare 特例，单点 overlay）。 加 `effort`（`/effort` 无参进 effort 子
 * 阶段浮层）。 加 `login`/`logout`（开登录模态 = Enter 后接管输入）。
 * 加 `sessions`（`/resume` 的别名，同一 handler、同一面板寿命）。 */
export type SideCommandScope = 'session' | 'queue' | 'steer' | 'tool' | 'lifecycle';
export const SIDE_OPERATIONS = ['close', 'new'] as const;

export const OVERLAY_TAKES_OVER_INPUT_COMMANDS = [
  'diff',
  'resume',
  'workspace',
  // `/sessions` 与 `/resume` 同一个 handler（同一 picker 寿命），
  // 因此同样接管输入。
  'sessions',
  'new',
  'clear',
  'rewind',
  'undo',
  'jump',
  'model',
  'preset',
  'effort',
  'settings',
  'config',
  'preferences',
  'prefs',
  'display',
  'statusline',
  'status',
  'usage',
  'login',
  'logout',
] as const;

/** The DSH CommandRuntime surface (duck-typed seam). */
export interface CommandRuntimeLike {
  list(agent: Agent): readonly CommandDescriptor[];
  register(
    definition: {
      name: string;
      description: string;
      input?: { hint: string };
      handler: (invocation?: Pick<CommandInvocation, 'agent' | 'rawInput'> & Partial<Pick<CommandInvocation, 'signal'>>) =>
        { kind: 'success' | 'error'; text?: string } | Promise<{ kind: 'success' | 'error'; text?: string }>;
      /**
       * Host `CommandDefinition` field (dsh-commands `types.d.ts:52`; the host
       * forwards it at register — `lib/index.js:170` — and omits
       * `args: parsed.rawInput` from the `command/run` / `command/done`
       * session-event payloads when false, `lib/index.js:337`).
       * `/login` `/logout` 的第二个词可能是误粘的密钥，
       * 必须显式 `recordInput: false` 防止原文持久化进 Session Log。
       */
      recordInput?: boolean;
      definitionId?: CommandDescriptor['definitionId'];
      sideScope?: SideCommandScope;
      /** Presentation metadata retained in the catalog. Enter routing does not
       * consult it; the input hint still drives Tab completion. */
      submitBare?: boolean;
      /**
       * dsh-build presentation-only metadata: the command's handler will TAKE OVER input after Enter
       * (opens a modal or starts a session transition). The Rust composer
       * buffers printable keys in the resolve window instead of letting them
       * land in a draft that the panel/transition would swallow — zero
       * deterministic key loss. Like `submitBare`, this rides the per-agent
       * view overlay (the host's normalizeDefinition strips unknown register
       * fields); optional, JSON-safe, missing = `false`.
       */
      takesOverInput?: boolean;
    },
  ): () => void;
  execute(
    agent: Agent,
    line: string,
    submittedAttachments: readonly CommandSubmitAttachment[],
    signal: AbortSignal,
  ): Promise<unknown>;
}

/**
 * JSON-safe command descriptor for the Rust menu (names never hardcoded).
 * `submitBare` is retained as presentation metadata; Enter routing does not
 * consult it. `requiresInput` declares that a bare command needs input.
 * `takesOverInput` declares the post-Enter input ownership transfer.
 */
export function commandToDto(cmd: {
  name: string;
  description: string;
  input?: { hint: string };
  submitBare?: boolean;
  requiresInput?: boolean;
  aliases?: string[];
  takesOverInput?: boolean;
}): {
  name: string;
  description: string;
  input?: { hint: string };
  submitBare?: boolean;
  requiresInput?: boolean;
  aliases?: string[];
  takesOverInput?: boolean;
} {
  const dto: {
    name: string;
    description: string;
    input?: { hint: string };
    submitBare?: boolean;
    requiresInput?: boolean;
    aliases?: string[];
    takesOverInput?: boolean;
  } = {
    name: cmd.name,
    description: cmd.description,
  };
  if (cmd.input !== undefined && typeof cmd.input.hint === 'string') {
    dto.input = { hint: cmd.input.hint };
  }
  if (cmd.submitBare === true) {
    dto.submitBare = true;
  }
  if (cmd.requiresInput === true) dto.requiresInput = true;
  if (cmd.takesOverInput === true) {
    dto.takesOverInput = true;
  }
  return dto;
}

/**
 * `/model <name> [effort]` 与 `/effort [档位]` 直切回调的
 * 结算面。`applied` = 已受理进 lane（或浮层已推）：应用反馈由 lane task 的
 * `command_result` / 面板本身单一呈现，execute 结算不带 text 的 executed
 * （/new 的 同因——迟到的空 text 结算会把异步反馈覆盖成裸 ✓）。
 * `rejected` = 同步拒绝 / 中性提示，text 与可选 outcome 随 executed 立即
 * 结算（分流：error → ✗、warning → ⚠、缺省 → 中性）。
 */
export type ModelSwitchOutcome =
  | { status: 'applied' }
  | { status: 'rejected'; text: string; outcome?: CommandOutcome };

/**
 * 用户级 `/thinking on|off` 的结算面。`applied` 携带成功反馈（当前与后续内容
 * 已按用户级默认即时生效）；`rejected` 携带用法/保存失败/冲突文案，且当前
 * 状态保持不变（绝不假成功）。`undefined` 参数 = 空命令的用法与当前值。
 */
export type ThinkingCommandOutcome =
  | { status: 'applied'; text: string; outcome?: CommandOutcome }
  | { status: 'rejected'; text: string; outcome?: CommandOutcome };

/**
 * Phase 2：`/display` 与 `/status` 的 picker 控制事件构造器。由 wiring 层
 * （index.ts）注入 —— 需要读取当前 effective 显示/状态配置，CommandBridge
 * 不持有配置状态。
 */
export interface CommandBridgeOptions {
  sidePane?: boolean;
  openSide?: (input?: string, line?: string) => void;
  sideQueueAvailable?: () => boolean;
  closeShell?: () => Promise<boolean>;
  /** 构造 `display_picker` 控制事件（当前 effective 显示配置）。 */
  displayPickerEvent: () => PresentationEvent;
  /** 构造 `status_picker` 控制事件（当前 effective 状态行条目）。 */
  statusPickerEvent: () => PresentationEvent;
  reloadSettings?: () => { text: string; outcome: CommandOutcome };
  /**
   * 构造 `usage` 控制事件（打开只读 `/usage` 面板）。载荷为空：面板读取
   * 既有 `status_snapshot` 值，不接收第二份统计快照。未接线时 `/usage`
   * 给出诚实的不可用反馈。
   */
  openMcp?: () => void;
  usageEvent?: () => PresentationEvent;
  /** switch only the current TUI renderer; the Session Log and agent stay put. */
  screenModeEvent: (mode: 'fullscreen' | 'minimal') => PresentationEvent;
  /**
   * `/transcript` 全量转写逃逸面（Minimal）—— Rust 从
   * 自身 presentation 折出全量投影并 print-once 落原生 scrollback。未提供时
   * 不注册（降级面无此命令）。
   */
  transcriptEvent?: () => PresentationEvent;
  /** Host checks for the doctor sheet. Rust adds terminal capabilities. */
  doctorEvent?: () => PresentationEvent | undefined | Promise<PresentationEvent | undefined>;
  /** reprint the latest truncated committed Minimal block in full. */
  expandEvent: () => PresentationEvent;
  /** /fork 取最近的 turn/end（结束原因不限），directive 仅预填草稿。
   * 同步返回 rejected 时已推送拒绝提示，调用方不再显示创建中的消息。 */
  forkNow?: (directive?: string) => 'started' | 'rejected';
  /** rewind picker 控制事件（payload 与 fork_picker 同形，只读折自
   *  Session Log）。`/rewind`、`/undo` 打开时调用。 */
  rewindPickerEvent(): PresentationEvent;
  /**
   * `/jump` is a bare Fullscreen turn picker. It carries no target;
   * rows/preview/confirm are Rust-local and no action returns.
   */
  jumpPickerEvent?: () => PresentationEvent;
  /**
   * rework: bare `/timeline` is a mode-guarded control request. This
   * callback only builds the `timeline_toggle` control event; Rust owns the
   * guard against its ACTUAL current screen mode and, in Fullscreen, emits the
   * `timeline-toggle` action that persists the one `showTimeline` setting. The
   * effective snapshot returns through the existing `display_config` control
   * event; TS never caches a second preference or screen-mode fact.
   */
  timelineToggleEvent?: () => PresentationEvent;
  /**
   * 构造 `model_picker` 控制事件。起为**扁平列表**
   * （全目录条目 + provider 行元数据，无 providers 阶段），且因 listModels
   * 异步读目录可为 Promise（已有的同步构造方保持兼容——union 类型）。
   */
  modelPickerEvent: () => PresentationEvent | Promise<PresentationEvent>;
  /**
   * `/model <name> [effort]` 直切。两词参数的解析在 bridge（本文件
   * execute 拦截臂）；provider 定位（目录命中 → 目录 provider，未命中 →
   * 沿用当前 provider，绝不以目录缺席拒绝）与 effort 枚举校验在回调
   * （lifecycle 注入，TS 动作侧——Rust 不持校验策略）。applied 臂的结算
   * 见 `ModelSwitchOutcome`。
   */
  modelDirectSwitch?: (name: string, effort: string | undefined) => Promise<ModelSwitchOutcome>;
  /**
   * `/effort [档位]`。无参：当前模型 reasoning → 推 effort 子阶段浮层
   * （applied 臂结算空手，面板即反馈）；非 reasoning → 中性提示
   * （rejected 无 outcome）。带参：原地改当前模型 effort（校验同直切）。
   */
  effortCommand?: (arg: string | undefined) => Promise<ModelSwitchOutcome>;
  /**
   * `/thinking [on|off]` — 用户级思考默认展开态。
   * 只读写 user 层；`undefined` = 空命令的用法/当前值。保存失败、权限或
   * revision 冲突必须返回 rejected（当前状态不变），绝不假成功。
   */
  thinkingCommand?: (mode: 'on' | 'off' | undefined) => Promise<ThinkingCommandOutcome>;
  /** 构造 `permission_picker` 控制事件（不可用时返回 command_result）。 */
  permissionPickerEvent: () => PresentationEvent;
  openAgentPreset?: () => Promise<void>;
  /**
   * open the current queue panel. Stage 4 an empty queue returns
   * `undefined`, so `/queue` reports inline instead of opening an empty panel.
   */
  queueEvent?: () => PresentationEvent | undefined;
  /**
   * Stage 4: `/todo` opens the Todo surface. The data is already projected by
   * the durable `todo/write` fold; this is presentation only (Fullscreen
   * ModalSheet / Minimal inline block).
   */
  todoEvent?: () => PresentationEvent;
  /**
   * open the Tasks surface (`/tasks`). Minimal has no Ctrl+G —
   * the slash command is the discoverable entry (Rust renders the read-only
   * list overlay there; Fullscreen behaves like Ctrl+G).
   */
  tasksEvent?: () => PresentationEvent;
  enableTeam?: () => Promise<void>;
  /** ask Rust to copy the latest Assistant block.
   * `turn` ≠ undefined copies that completed turn in
   * full (`/copy <N>`); the Rust projection owns the turn text fold. */
  copyEvent?: (turn?: number) => PresentationEvent;
  /**
   * `/copy <N>` 的回合折取改走 TS 投影 —— Rust
   * turn 折取按「组头间全部非空 body」收取，fold-only 技术节点（请求组装、
   * queue splice、title-llm）的原始 JSON body 会一并泄漏进剪贴板。实现从
   * Session Log 只读折取 user+assistant 正文（`foldTurnCopyText`）并直接
   * 复制；缺回合给中性 command_result。无参 `/copy`（最近 Assistant）不受
   * 影响，仍走 `copyEvent`（Assistant 节点折取无此问题）。
   */
  copyTurn?: (turn: number) => void;
  /** explicit `/steer <text>` fallback for terminals without Ctrl+Enter. */
  canSteer?: boolean;
  /**
   * `/resume` guard. Returns `null` when the restart may
   * proceed (idle incl. no background job + empty queue + no pending
   * approval/question + no transition in flight), otherwise the neutral
   * required-action hint shown as a command hint. The draft-empty arm is
   * Rust-owned (the composer emits command-submit only on commit).
   */
  resumeGuardHint?: () => string | null;
  resumePickerEvent?: () => Promise<PresentationEvent>;
  openWorkspace?: () => Promise<void>;
  /** /new and /clear keep an already clean draft. */
  newSession?: () => void | Promise<void>;
  /**
   * `/settings` snapshot. The `config-save` action returns the draft fields
   * with their storage baselines and versions.
   */
  settingsPickerEvent?: () => PresentationEvent;
  /**
   * `/login` `/logout` 的登录列表数据面——一帧
   * `phase: 'listing'` 的 `login_attempt` 全量快照（行模型 `src/login.ts`，
   * 只读宿主活面）；`ctx.authorization` 缺失时返回一行中性的
   * `command_result` 降级事件（不崩）。异步（record describe 面是
   * Promise），`/resume` 的 `resumePickerEvent` 同款。注意：本构造器**只**
   * 在真正推送时由 `pushLoginListing` 推进 revision 判据——
   * `/login <provider>` 的解析构建不推不占号。
   */
  loginListingEvent?: () => PresentationEvent | Promise<PresentationEvent>;
  /**
   * `/login <provider>` 直达与 login-select 的共享入口 —— lifecycle
   * 注入：现场构造本次尝试的 LoginBridge 并 `begin(row)`（交接语义见
   * lifecycle）。`rowId` 是列表行的稳定身份（统一行身份，多目标时 bridge
   * 先推列表让用户选、绝不猜）。`'started'` = 尝试已受理（后续反馈由
   * LoginBridge 的快照帧单一呈现）；`'unsupported'` = 该行不可登（中性提示）。
   */
  loginBegin?: (rowId: string) => 'started' | 'unsupported';
  /**
   * `/logout` 的登出列表数据面（登出目标集合，src/login-logout.ts；
   * 与登录列表共用同一套行身份与 `login_attempt` listing 帧）。未提供时
   * `/logout` 退回 `loginListingEvent` 的登录列表（降级语义，既有测试
   * 与降级组合不受影响）。
   */
  logoutListingEvent?: () => PresentationEvent | Promise<PresentationEvent>;
  /**
   * 登出执行器 —— logout listing 的 Enter（login-select）与
   * `/logout <provider>` 单目标直达共用；删除反馈经其注入的 pushResult
   * 单一呈现（同因，execute 结算空手）。未提供时带参 `/logout` 维持
   * 的中性提示。
   */
  logoutRun?: (rowId: string) => Promise<void>;
  /**
   * diagnostic sink for the native skill catalog (unavailable
   * registry/cwd, failed refresh). Catalog failures are presentation
   * degradations: the menu keeps the last-good (same identity) or stays empty;
   * they never block commands or submit.
   */
  skillCatalogWarn?: (message: string) => void;
}

export function commandOutcome(execution: unknown):
  | { kind: 'unknown' }
  | { kind: 'executed'; text?: string; outcome?: CommandOutcome } {
  if (execution === undefined) return { kind: 'unknown' };
  if (typeof execution !== 'object' || execution === null || !('result' in execution)) {
    throw new Error('Command result unavailable');
  }
  const result = execution.result;
  if (typeof result !== 'object' || result === null || !('kind' in result)
      || (result.kind !== 'success' && result.kind !== 'error')) {
    throw new Error('Command result unavailable');
  }
  return {
    kind: 'executed',
    ...('text' in result && typeof result.text === 'string' ? { text: result.text } : {}),
    outcome: result.kind,
  };
}

/**
 * outcome face of a `command_result` feedback line.
 * `success` → ✓ green, `error` → ✗ red, `warning` → ⚠ amber; absent =
 * neutral (no prefix, gray). Optional payload field — old Rust binaries and
 * old payloads keep working (向后兼容).
 */
export type CommandOutcome = 'success' | 'error' | 'warning';

/**
 * 官方权限预设值 → 双语显示名。zh 态取本地中文
 * 映射（permission-presets 官方包未提供中文资源）；en 态取官方英文名
 * （AGENTS.md Grok-first）。未命中的预设回退官方 value（不编造）。官方英文原文保留在官方命令
 * 的 与细节回显里，这里只包装提示条主文案（不改任何写入语义）。
 */
const PERMISSION_PRESET_LABEL_KEYS: Record<string, string> = {
  'read-only': 'perm.label.read_only',
  'workspace-write': 'perm.label.workspace_write',
  'danger-full-access': 'perm.label.danger_full_access',
  custom: 'perm.label.custom',
  // `auto` 独立文案 —— 语义是宿主 autoAdmit 集成（experimental
  // per-call），绝不呈现为「始终批准」。官方 optionOf('auto').name 落回
  // 裸键名（spec 无 name），不补键则 zh 态原样漏出英文。
  auto: 'perm.label.auto',
};

/**
 * 预设显示名 —— 环/`/permission` 下拉/常驻徽标三处统一的
 * 唯一映射点。zh 态走本地键表（permission-presets 官方包未提供中文资源）；
 * en 态官方名优先（DSH 数据不译），官方名缺失或就是裸键名（`auto` 的官方
 * 形状）时回退本地 en 列，再回退原始键。永不编造。locale 即当前 UI locale
 * （快照 lane 的 `deps.locale` 同为 `uiLocale()` —— 单一事实源），徽标值与
 * values.locale 同帧折出。
 */
export function permissionPresetDisplayName(value: string, officialName: string): string {
  const key = PERMISSION_PRESET_LABEL_KEYS[value];
  if (key !== undefined) {
    if (uiLocale() === 'zh') return t(key);
    if (officialName.length > 0 && officialName !== value) return officialName;
    return t(key);
  }
  return officialName.length > 0 ? officialName : value;
}

/**
 * 权限应用回执文案：与选择器共用同一个显示名来源。
 * - 已知预设：zh 走本地中文名；en 有效官方名优先，缺失/裸键名回退本地 en 列。
 * - 未映射预设：有官方名时显示原名+原值，否则仅显示原值，不编造译名。
 */
export function permissionApplyHintText(value: string, officialName = ''): string {
  const label = permissionPresetDisplayName(value, officialName);
  if (label !== value) {
    return t('perm.applied.labeled', { label, value });
  }
  return t('perm.applied.plain', { value });
}
