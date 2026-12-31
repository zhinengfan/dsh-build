import type { Agent } from '@deepseek-ai/dsh-agent';
import type { CommandSubmitAttachment } from '@deepseek-ai/dsh-commands/types';
import type { PresentationEvent } from './types.js';
import type { LoginBridge } from './login-bridge.js';
import type { AccountLoginBridge } from './login-account.js';
import { type AgentPresetsLike, type SkillRegistryLike, type WorkingDirectoryLike } from './skills.js';
import type { CommandRuntimeLike, CommandBridgeOptions, CommandOutcome } from './commands/catalog.js';
/** One bridge per agent. */
export declare class CommandBridge {
    private readonly pushControl;
    private version;
    private readonly onExit;
    private readonly options;
    /**
     * 最后**推送**给 Rust 的 `login_attempt` 帧 revision（同时
     * 覆盖 listing 帧与尝试相帧 —— LoginBridge 的注入 pushControl 经
     * `advanceLoginRevision` 写回本指针）。login-select/answer/cancel/close
     * 的过期判据：不匹配整帧丢弃，不结算当前尝试（合同 §2.1）。只在真正
     * 推送时推进——`/login <provider>` 的解析构建不推不占号。
     */
    loginRevision: number;
    /**
     * 当前在飞的登录尝试桥（每次 begin 现场构造，由 lifecycle 的
     * loginBegin 接线装入）。登录选择器的 login-answer/login-cancel 臂经此
     * 送达 prompt resolver / 取消。结算后仍持有 —— 迟到写入呈现
     * 由它的 record-updated 订阅继续承担，直到下一次 begin 交接。
     * 账号行装入 AccountLoginBridge（同一 union：answer 是 no-op——账号臂无
     * prompt，login-cancel 复用为 cancelSignIn）。
     */
    loginBridge: LoginBridge | AccountLoginBridge | null;
    /**
     * 最后推送的 listing 属于哪条命令 —— listing 的 Enter
     * （login-select）路由判据：logout 列表的行进登出执行器，login 列表的行
     * 进 loginBegin。两表共用同一套行身份（loginRowId），路由只看打开列表的
     * 帧；尝试相帧不改写它（login-select 只在 listing 相发生）。
     */
    loginListingMode: 'login' | 'logout';
    /**
     * presentation overlay (agent id + '\u0000' + command name → metadata):
     * the official `permission` command is registered by DSH's
     * `permission-presets` plugin, so its input hint cannot carry the
     * `submitBare` metadata via `register` (the host's normalizeDefinition
     * strips unknown fields — the same constraint applies to every dsh-build
     * command, including our own registrations). `refresh` annotates the
     * per-agent view overlay instead — the registry entry itself is untouched.
     * the same overlay now also carries
     * `takesOverInput` for every command whose handler opens a modal or starts
     * a transition (the input-ownership declaration surface).
     */
    private readonly metadataOverlay;
    /**
     * native skill catalog + current-agent submit lookup. The catalog is a
     * presentation projection only: the Rust composer uses it for candidate rows,
     * while the host remains the sole authority for whether a head slash line is
     * a registered command, a user-invocable skill, or unknown.
     */
    private readonly skillCatalog;
    private skillSeams;
    constructor(pushControl: (event: PresentationEvent) => void, onExit: () => void, options?: CommandBridgeOptions);
    private queueAvailability?;
    /** The side pane's catalog can change with the queue. Publish them together. */
    commandsForQueue(commands: Pick<CommandRuntimeLike, 'list'>, agent: Agent, queued: boolean): PresentationEvent | undefined;
    private sideRestriction;
    sideOperation(registry: Pick<CommandRuntimeLike, 'list'>, agent: Agent, line: string): string | undefined;
    firstSideCommandError(commands: Pick<CommandRuntimeLike, 'list'>, agent: Agent, line: string): Promise<string | undefined>;
    /**
     * `/login <provider>` 直达回调（登录选择器的 login-select 臂与
     * 本类 execute 拦截臂共用）。options 私有，经此只读暴露给动作侧。
     */
    get loginBegin(): ((rowId: string) => 'started' | 'unsupported') | undefined;
    /**
     * 登出执行器（登录选择器的 login-select 臂在 logout listing 上
     * 经此路由）。options 私有，经此只读暴露给动作侧。
     */
    get logoutRun(): ((rowId: string) => Promise<void>) | undefined;
    /**
     * （列表闭合）：logout listing 的 Enter 臂 —— 执行登出，随后把
     * 已打开的登出列表**刷新**为一帧新的全量快照（revision 递增，含最新行状
     * 态）。选「刷新」不选「关闭」：与 /settings 面板同款交互（apply 后重推、
     * 面板不关）；多目标登出不必重开列表；全量快照语义下旧行必然被新帧取代，
     * 不存在滞留的旧「已登录」行。只有本臂刷新（Enter 只能来自打开的模态）；
     * `/logout <provider>` 直达走裸 `logoutRun`——composer 路径下模态未打开
     * （模态占键盘焦点时命令根本进不来），绝不凭空推帧开面板。
     */
    runLogoutFromListing(rowId: string): Promise<void>;
    /**
     * `login_attempt` 帧（listing 或尝试相）的统一 revision 推进点
     * —— 判据语义不变：只认推送过的帧。LoginBridge 的注入 pushControl 与
     * listing 推送都走这里。
     */
    advanceLoginRevision(event: PresentationEvent): void;
    /**
     * 推 `login_attempt` listing 并把 `loginRevision` 指针推进到该帧。
     * 非 login_attempt 事件（中性降级的 command_result）原样透传、不占号。
     * `mode` 记录本帧属于哪条命令（login-select 的路由判据）——
     * mode 跟随**实际打开的列表**，不是发起命令：`/logout` 在登出列表未接线
     * 时退开登录列表，mode 仍为 login（Enter 路由不受降级影响）。
     */
    private pushLoginListing;
    /**
     * Register `/exit`（dsh-build 的纯 TUI 命令；`/quit` 为其第二注册名）进共享 registry；当提供
     * `options`（Phase 2 的 picker 事件构造器 + 的 screen-mode/expand
     * 事件构造器）时再注册 `/display`、`/status`（推送对应 picker 控制事件）、
     * `/fullscreen`（第二名 `/full`）、`/minimal`（推送 `screen_mode` 控制事件）与 `/expand`
     * （推送 `expand` 控制事件）—— 它们的 handler 只推送对应控制事件并返回
     * success，不执行任何模型侧动作。订阅 `commands/change` 保持 registry
     * view 刷新。返回 disposer。
     */
    install(ctx: {
        commands: CommandRuntimeLike;
        skills?: SkillRegistryLike;
        agentPresets?: AgentPresetsLike;
        workingDirectory?: WorkingDirectoryLike & {
            get?(session: Agent['session']): string;
        };
        on(name: string, listener: () => void): () => boolean;
    }, agent: Agent): () => void;
    /**
     * the direct-start path starts the TUI after the first catalog push; a
     * push before ready is dropped by the binding's ready gate. Re-run the
     * catalog observation once the TUI is ready (and after any bind).
     */
    refreshSkills(): void;
    /**
     * same-Agent `working-directory/change` is a catalog identity change.
     * The lifecycle's existing exact-session `session/event` subscription calls
     * this; old rows and any in-flight old-cwd result are discarded immediately.
     */
    invalidateSkillCatalog(): void;
    /** Push the current registry view (name-sorted, scoped to the agent). */
    refresh(ctx: {
        commands: Pick<CommandRuntimeLike, 'list'>;
    }, agent: Agent): void;
    private commandEvent;
    unavailable(registry: Pick<CommandRuntimeLike, 'list'>, agent: Agent, bound: boolean): string[];
    catalog(registry: Pick<CommandRuntimeLike, 'list'>, agent: Agent, side: boolean, bound?: boolean): ({
        name: string;
        description: string;
        input?: {
            hint: string;
        };
        submitBare?: boolean;
        requiresInput?: boolean;
        aliases?: string[];
        takesOverInput?: boolean;
    } | {
        name: string;
        description: string;
        submitBare: boolean;
    })[];
    /**
     * Execute one typed slash line. Returns:
     * - `{ kind: 'executed' }` — resolved + executed (never sent to the model);
     * - `{ kind: 'unknown' }` — parses as a command but is not in the registry
     *   (the TUI shows a hint; nothing goes to the model);
     * - `{ kind: 'not-a-command' }` — the line does not parse as a command
     *   (submit it as an ordinary user message).
     */
    execute(ctx: {
        commands: Pick<CommandRuntimeLike, 'list' | 'execute'>;
        submitSteer?: (text: string) => void;
    }, agent: Agent, line: string, prepareAttachments?: (signal: AbortSignal) => Promise<readonly CommandSubmitAttachment[]>, signal?: AbortSignal): Promise<{
        kind: 'executed';
        text?: string;
        outcome?: CommandOutcome;
    } | {
        kind: 'submitted';
    } | {
        kind: 'skill';
        name: string;
    } | {
        kind: 'skill-unavailable';
        reason: string;
    } | {
        kind: 'unknown';
    } | {
        kind: 'not-a-command';
    }>;
    private lookupSkill;
}
export { commandToDto, permissionPresetDisplayName, permissionApplyHintText } from './commands/catalog.js';
export type { CommandRuntimeLike, ModelSwitchOutcome, ThinkingCommandOutcome, CommandBridgeOptions, CommandOutcome, } from './commands/catalog.js';
