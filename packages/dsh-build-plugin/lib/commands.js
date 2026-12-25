import { planStatusFor } from './runtime/plan-goal.js';
import { parseCommand } from '@deepseek-ai/dsh-commands';
import { builtinCommandName, builtinCommandTokens, resolveCommand } from '@deepseek-ai/dsh-commands/builtin';
import { buildLogoutRefreshClosedEvent, buildLogoutRefreshUnreadableEvent } from './login-logout.js';
import { loginListingWithFocus, matchLoginRowsByProvider } from './login.js';
import { t, uiLocale } from './i18n.js';
import { resolveUserInvocableSkill, SkillCatalogBridge, } from './skills.js';
import { SIDE_OPERATIONS, OVERLAY_TAKES_OVER_INPUT_COMMANDS, commandToDto, commandOutcome, permissionApplyHintText } from './commands/catalog.js';
import { registerTuiCommands } from './commands/register.js';
/** Message of an arbitrary cleanup failure, preserving non-Error values. */
function messageOf(error) {
    return error instanceof Error ? error.message : String(error);
}
/** Host official permission preset name, from the same catalog surface as the picker. */
function officialPermissionName(agent, value) {
    try {
        const pp = agent.ctx?.get?.('permissionPresets');
        const name = pp?.optionOf?.(value)?.name;
        return typeof name === 'string' ? name : '';
    }
    catch {
        return '';
    }
}
/**
 * Attempt every attempt-owned resource once, newest first, collecting named
 * failures instead of stopping at the first throw. The caller owns the array;
 * this is only the exception-isolated loop, not a second registry/framework.
 */
function disposeResources(resources) {
    const failures = [];
    for (let index = resources.length - 1; index >= 0; index -= 1) {
        const resource = resources[index];
        try {
            resource.dispose();
        }
        catch (error) {
            failures.push(`${resource.label}: ${messageOf(error)}`);
        }
    }
    return failures;
}
/**
 * Keep the original install failure primary. Cleanup diagnostics are attached
 * without replacing the host Error or its existing `cause`:
 * - no existing cause: standard `cause` is the cleanup Error;
 * - existing cause: the host cause is left untouched and the cleanup Error is
 *   attached under a private symbol (non-enumerable), so both survive;
 * - frozen/non-extensible Error: an AggregateError wrapper keeps the original
 *   Error in `.errors[0]` (name/message/stack context) and cleanup second;
 * - non-Error: an Error preserves the original value as its message and
 *   cleanup as cause.
 * No message/stack mutation, no WeakMap registry, no logging framework.
 */
const CLEANUP_CAUSE = Symbol.for('dsh-build.cleanup-cause');
function withInstallCleanupFailures(error, failures) {
    if (failures.length === 0)
        return error;
    const cleanup = new Error(`command install rollback cleanup failed: ${failures.join('; ')}`);
    if (error instanceof Error) {
        let attached = false;
        try {
            Object.defineProperty(error, CLEANUP_CAUSE, {
                value: cleanup,
                configurable: true,
                enumerable: false,
                writable: false,
            });
            attached = true;
        }
        catch {
            // Frozen/non-extensible host Error: fall through to a wrapper.
        }
        const holder = error;
        if (holder.cause === undefined) {
            try {
                holder.cause = cleanup;
                attached = true;
            }
            catch {
                // The symbol may still carry cleanup; otherwise wrapper below.
            }
        }
        if (attached)
            return error;
        // Preserve the host Error (and its stack) as the first aggregate entry.
        return new AggregateError([error, cleanup], error.message);
    }
    return new Error(String(error), { cause: cleanup });
}
/** One bridge per agent. */
export class CommandBridge {
    pushControl;
    version = 0;
    onExit;
    options;
    /**
     * 最后**推送**给 Rust 的 `login_attempt` 帧 revision（同时
     * 覆盖 listing 帧与尝试相帧 —— LoginBridge 的注入 pushControl 经
     * `advanceLoginRevision` 写回本指针）。login-select/answer/cancel/close
     * 的过期判据：不匹配整帧丢弃，不结算当前尝试（合同 §2.1）。只在真正
     * 推送时推进——`/login <provider>` 的解析构建不推不占号。
     */
    loginRevision = 0;
    /**
     * 当前在飞的登录尝试桥（每次 begin 现场构造，由 lifecycle 的
     * loginBegin 接线装入）。登录选择器的 login-answer/login-cancel 臂经此
     * 送达 prompt resolver / 取消。结算后仍持有 —— 迟到写入呈现
     * 由它的 record-updated 订阅继续承担，直到下一次 begin 交接。
     * 账号行装入 AccountLoginBridge（同一 union：answer 是 no-op——账号臂无
     * prompt，login-cancel 复用为 cancelSignIn）。
     */
    loginBridge = null;
    /**
     * 最后推送的 listing 属于哪条命令 —— listing 的 Enter
     * （login-select）路由判据：logout 列表的行进登出执行器，login 列表的行
     * 进 loginBegin。两表共用同一套行身份（loginRowId），路由只看打开列表的
     * 帧；尝试相帧不改写它（login-select 只在 listing 相发生）。
     */
    loginListingMode = 'login';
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
    metadataOverlay = new Map();
    /**
     * native skill catalog + current-agent submit lookup. The catalog is a
     * presentation projection only: the Rust composer uses it for candidate rows,
     * while the host remains the sole authority for whether a head slash line is
     * a registered command, a user-invocable skill, or unknown.
     */
    skillCatalog;
    skillSeams = null;
    constructor(pushControl, onExit, options) {
        this.pushControl = pushControl;
        this.onExit = onExit;
        this.options = options ?? null;
        this.skillCatalog = new SkillCatalogBridge(pushControl, (message) => this.options?.skillCatalogWarn?.(message));
    }
    queueAvailability;
    /** The side pane's catalog can change with the queue. Publish them together. */
    commandsForQueue(commands, agent, queued) {
        const version = String(queued) + '/' + agent.status;
        if (this.queueAvailability === version)
            return;
        const event = this.commandEvent(commands, agent);
        this.queueAvailability = version;
        return event;
    }
    sideRestriction(agent, cmd, bound) {
        const builtin = builtinCommandName(cmd);
        if (builtin === 'permission' || builtin === 'compact')
            return;
        const meta = this.metadataOverlay.get(agent.id + '\u0000' + cmd.name);
        if (!meta?.sideScope || meta.definitionId !== cmd.definitionId)
            return t('side.main_command', { name: cmd.name });
        switch (meta.sideScope) {
            case 'queue': return bound && this.options?.sideQueueAvailable?.() ? undefined : t('cmd.queue.empty');
            case 'steer': return bound && agent.status === 'running' ? undefined : t('side.no_running');
            case 'tool': return bound && agent.session?.snapshotEvents().slice(agent.session.inheritedEventCount)
                .some(e => e.type === 'tool/result' || e.type === 'tool/call') ? undefined : t('side.no_tool');
            default: return;
        }
    }
    sideOperation(registry, agent, line) {
        const parsed = parseCommand(line);
        if (!parsed)
            return;
        const cmd = resolveCommand(parsed.name, registry.list(agent));
        const meta = cmd && this.metadataOverlay.get(agent.id + '\u0000' + cmd.name);
        if (cmd && meta?.sideScope === 'lifecycle' && meta.definitionId === cmd.definitionId)
            return parsed.rawInput.trim();
    }
    async firstSideCommandError(commands, agent, line) {
        const token = line.slice(1).split(/\s/u, 1)[0] ?? '';
        const descriptor = resolveCommand(token, commands.list(agent));
        if (descriptor)
            return this.sideRestriction(agent, descriptor, false);
        if (this.skillSeams && parseCommand(line)) {
            const skill = await resolveUserInvocableSkill(this.skillSeams, agent, token, new AbortController().signal);
            if (skill)
                return;
        }
        return t('command.unknown', { name: '/' + token });
    }
    /**
     * `/login <provider>` 直达回调（登录选择器的 login-select 臂与
     * 本类 execute 拦截臂共用）。options 私有，经此只读暴露给动作侧。
     */
    get loginBegin() {
        return this.options?.loginBegin;
    }
    /**
     * 登出执行器（登录选择器的 login-select 臂在 logout listing 上
     * 经此路由）。options 私有，经此只读暴露给动作侧。
     */
    get logoutRun() {
        return this.options?.logoutRun;
    }
    /**
     * （列表闭合）：logout listing 的 Enter 臂 —— 执行登出，随后把
     * 已打开的登出列表**刷新**为一帧新的全量快照（revision 递增，含最新行状
     * 态）。选「刷新」不选「关闭」：与 /settings 面板同款交互（apply 后重推、
     * 面板不关）；多目标登出不必重开列表；全量快照语义下旧行必然被新帧取代，
     * 不存在滞留的旧「已登录」行。只有本臂刷新（Enter 只能来自打开的模态）；
     * `/logout <provider>` 直达走裸 `logoutRun`——composer 路径下模态未打开
     * （模态占键盘焦点时命令根本进不来），绝不凭空推帧开面板。
     */
    async runLogoutFromListing(rowId) {
        await this.options?.logoutRun?.(rowId);
        if (this.loginListingMode !== 'logout')
            return;
        try {
            const event = await this.options?.logoutListingEvent?.();
            if (event !== undefined && event.kind === 'login_attempt') {
                this.pushLoginListing(event, 'logout');
                return;
            }
            // （listingUnreadableRefresh）：刷新读取失败（数据面降级为非
            // listing 帧）时删除动作已经执行——旧「已登录」帧绝不能滞留：先推递增
            // revision 的 closed 帧关层（Rust 只认 login_attempt 的 closed，且丢弃
            // revision 不递增的帧），再补一行**事后措辞**的结果——首开列表的「未
            // 做任何更改」不得复用到删除后的刷新上。
            this.pushLoginListing(buildLogoutRefreshClosedEvent(this.loginRevision + 1), 'logout');
            this.pushControl(buildLogoutRefreshUnreadableEvent());
        }
        catch {
            // 刷新失败也不得留旧帧（旧「已登录」行滞留）：退回关闭——revision 递
            // 增的 closed 帧关层，结果反馈由 command_result 承担。
            this.pushLoginListing(buildLogoutRefreshClosedEvent(this.loginRevision + 1), 'logout');
        }
    }
    /**
     * `login_attempt` 帧（listing 或尝试相）的统一 revision 推进点
     * —— 判据语义不变：只认推送过的帧。LoginBridge 的注入 pushControl 与
     * listing 推送都走这里。
     */
    advanceLoginRevision(event) {
        if (event.kind !== 'login_attempt')
            return;
        const revision = event.payload.revision;
        if (typeof revision === 'number')
            this.loginRevision = revision;
    }
    /**
     * 推 `login_attempt` listing 并把 `loginRevision` 指针推进到该帧。
     * 非 login_attempt 事件（中性降级的 command_result）原样透传、不占号。
     * `mode` 记录本帧属于哪条命令（login-select 的路由判据）——
     * mode 跟随**实际打开的列表**，不是发起命令：`/logout` 在登出列表未接线
     * 时退开登录列表，mode 仍为 login（Enter 路由不受降级影响）。
     */
    pushLoginListing(event, mode = 'login') {
        this.loginListingMode = mode;
        this.advanceLoginRevision(event);
        this.pushControl(event);
    }
    /**
     * Register `/exit`（dsh-build 的纯 TUI 命令；`/quit` 为其第二注册名）进共享 registry；当提供
     * `options`（Phase 2 的 picker 事件构造器 + 的 screen-mode/expand
     * 事件构造器）时再注册 `/display`、`/status`（推送对应 picker 控制事件）、
     * `/fullscreen`（第二名 `/full`）、`/minimal`（推送 `screen_mode` 控制事件）与 `/expand`
     * （推送 `expand` 控制事件）—— 它们的 handler 只推送对应控制事件并返回
     * success，不执行任何模型侧动作。订阅 `commands/change` 保持 registry
     * view 刷新。返回 disposer。
     */
    install(ctx, agent) {
        // the skill catalog is bound to this exact Agent. The seam object is
        // kept for the host-side submit lookup, which must resolve against the same
        // preset-scoped registry + effective cwd.
        const skillSeams = {
            skills: ctx.skills,
            agentPresets: ctx.agentPresets,
            workingDirectory: ctx.workingDirectory,
            on: ctx.on,
        };
        // (correction): a resource becomes owned at acquisition
        // time, inside registerCommand, not when a caller's push() eventually
        // runs. This removes the multi-argument evaluation-order leak.
        const resources = [];
        const overlayNames = [];
        const previousSkillSeams = this.skillSeams;
        const clearOverlays = () => {
            for (const name of overlayNames) {
                this.metadataOverlay.delete(agent.id + '\u0000' + name);
            }
        };
        const rollback = (error) => {
            const failures = disposeResources(resources);
            clearOverlays();
            this.skillSeams = previousSkillSeams;
            throw withInstallCleanupFailures(error, failures);
        };
        const registerCommand = (definition) => {
            let dispose;
            try {
                const scope = definition.sideScope ?? (definition.name === 'mcp' ? 'session' : undefined);
                const definitionId = scope ? ('dsh-build/' + definition.name) : undefined;
                dispose = ctx.commands.register(definitionId ? { ...definition, definitionId } : definition);
                const requiresInput = ['rename', 'steer'].includes(definition.name);
                if (scope || requiresInput) {
                    this.metadataOverlay.set(agent.id + '\u0000' + definition.name, {
                        ...(scope && { sideScope: scope, definitionId }),
                        ...(requiresInput && { requiresInput }),
                    });
                    overlayNames.push(definition.name);
                }
            }
            catch (error) {
                // Host refused this registration: unwind only this attempt's earlier
                // resources and keep the host failure primary.
                rollback(error);
            }
            resources.push({ label: `command "${definition.name}"`, dispose: dispose });
        };
        this.skillSeams = skillSeams;
        if (ctx.skills !== undefined || ctx.agentPresets !== undefined) {
            try {
                const dispose = this.skillCatalog.install(skillSeams, agent);
                resources.push({ label: 'skill catalog', dispose });
            }
            catch (error) {
                rollback(error);
            }
        }
        registerTuiCommands(registerCommand, agent, this.options, () => ctx.workingDirectory?.get?.(agent.session) ?? process.cwd(), () => this.onExit(), (event) => this.pushControl(event), (event, mode) => this.pushLoginListing(event, mode));
        try {
            const disposeChange = ctx.on('commands/change', () => this.refresh(ctx, agent));
            resources.push({ label: 'commands/change watch', dispose: disposeChange });
            // Retain submitBare metadata in the per-agent catalog. Enter routing
            // does not consult it; the host remains authoritative for execution.
            // 同一 overlay 是 `takesOverInput`
            // 的唯一生效面 —— 声明「Enter 后 handler 将接管输入」的全部命令（开
            // 模态/转型的命令集合在宿主 DTO 层声明，Rust 无命令名子集）。
            // 不标注：/exit（退出）、/copy /steer /transcript /doctor /expand
            // （无模态）、/fullscreen /minimal（渲染切换不夺草稿）、/queue /tasks
            // （面板 visible-only / 不拥有文本输入）。
            if (this.options !== null) {
                const overlay = (name, meta) => {
                    const key = agent.id + '\u0000' + name;
                    this.metadataOverlay.set(key, { ...this.metadataOverlay.get(key), ...meta });
                    if (!overlayNames.includes(name))
                        overlayNames.push(name);
                };
                overlay('permission', { submitBare: true, takesOverInput: true });
                overlay('btw', { submitBare: true });
                overlay('side', { submitBare: true });
                overlay('fork', { submitBare: true, takesOverInput: true });
                // Bare /model and /effort open their pickers; takesOverInput is
                // supplied by OVERLAY_TAKES_OVER_INPUT_COMMANDS.
                overlay('diff', { submitBare: true });
                overlay('model', { submitBare: true });
                overlay('effort', { submitBare: true });
                overlay('shell', { submitBare: true });
                overlay('team', { submitBare: true, takesOverInput: true });
                // Bare /thinking toggles the user preference.
                overlay('thinking', { submitBare: true });
                // Bare /login opens the login list; its hint still supports Tab and
                // provider input.
                overlay('login', { submitBare: true });
                for (const name of OVERLAY_TAKES_OVER_INPUT_COMMANDS) {
                    overlay(name, { takesOverInput: true });
                }
            }
            this.refresh(ctx, agent);
        }
        catch (error) {
            rollback(error);
        }
        let disposed = false;
        return () => {
            if (disposed)
                return;
            disposed = true;
            const failures = disposeResources(resources);
            clearOverlays();
            if (this.skillSeams === skillSeams)
                this.skillSeams = null;
            if (failures.length > 0) {
                // The caller (unbindChatWindow) isolates this observation face and
                // reports it; every other resource was already attempted.
                throw new Error(`command bridge cleanup failed: ${failures.join('; ')}`);
            }
        };
    }
    /**
     * the direct-start path starts the TUI after the first catalog push; a
     * push before ready is dropped by the binding's ready gate. Re-run the
     * catalog observation once the TUI is ready (and after any bind).
     */
    refreshSkills() {
        this.skillCatalog.refresh();
    }
    /**
     * same-Agent `working-directory/change` is a catalog identity change.
     * The lifecycle's existing exact-session `session/event` subscription calls
     * this; old rows and any in-flight old-cwd result are discarded immediately.
     */
    invalidateSkillCatalog() {
        this.skillCatalog.invalidateIdentity();
    }
    /** Push the current registry view (name-sorted, scoped to the agent). */
    refresh(ctx, agent) {
        this.pushControl(this.commandEvent(ctx.commands, agent));
    }
    commandEvent(registry, agent) {
        this.version += 1;
        const side = this.options?.sidePane === true;
        const commands = this.catalog(registry, agent, side);
        const unavailable = side ? this.unavailable(registry, agent, true) : [];
        return {
            seq: 0xffffffff, kind: 'commands', payload: { version: this.version, commands, ...(side && { unavailable }) }, control: true,
        };
    }
    unavailable(registry, agent, bound) {
        return registry.list(agent).flatMap(cmd => {
            if (!this.sideRestriction(agent, cmd, bound))
                return [];
            const builtin = builtinCommandName(cmd);
            return builtin ? [cmd.name, builtinCommandTokens.zh[builtin]] : [cmd.name];
        });
    }
    catalog(registry, agent, side, bound = true) {
        const descriptors = registry.list(agent);
        // The per-agent overlay annotates the live view without changing registry
        // entries. The host owns command execution and the input hint.
        const names = new Set(descriptors.map(cmd => cmd.name));
        return descriptors.flatMap((cmd) => {
            if (side && this.sideRestriction(agent, cmd, bound))
                return [];
            const annotated = this.metadataOverlay.get(agent.id + '\u0000' + cmd.name);
            const decorate = annotated !== undefined
                && (cmd.name !== 'permission' || builtinCommandName(cmd) === 'permission');
            const builtin = builtinCommandName(cmd);
            const dto = commandToDto(decorate ? { ...cmd, ...annotated } : cmd);
            if (builtin !== undefined && !names.has(builtinCommandTokens.zh[builtin])) {
                dto.aliases = [builtinCommandTokens.zh[builtin]];
            }
            if (builtin === 'plan') {
                dto.submitBare = true;
                dto.description = t('cmd.builtin.plan');
                dto.input = { hint: t('cmd.plan.input') };
            }
            if (builtin !== undefined && uiLocale() === 'zh') {
                dto.description = t(`cmd.builtin.${builtin}`);
            }
            if (annotated?.sideScope === 'lifecycle' && annotated.definitionId === cmd.definitionId) {
                if (!side)
                    dto.input = { hint: t('side.question_hint') };
                return [dto, ...SIDE_OPERATIONS.map(action => ({
                        name: cmd.name + ' ' + action, description: t('side.' + action), submitBare: true,
                    }))];
            }
            if (builtin === undefined || uiLocale() !== 'zh')
                return [dto];
            const name = builtinCommandTokens.zh[builtin];
            return names.has(name) ? [dto] : [dto, { ...dto, name }];
        });
    }
    /**
     * Execute one typed slash line. Returns:
     * - `{ kind: 'executed' }` — resolved + executed (never sent to the model);
     * - `{ kind: 'unknown' }` — parses as a command but is not in the registry
     *   (the TUI shows a hint; nothing goes to the model);
     * - `{ kind: 'not-a-command' }` — the line does not parse as a command
     *   (submit it as an ordinary user message).
     */
    async execute(ctx, agent, line, prepareAttachments, signal = new AbortController().signal) {
        const descriptors = ctx.commands.list(agent);
        const token = /^\/([^\s/:\\]+)(?=$|\s)/u.exec(line)?.[1];
        const descriptor = token === undefined ? undefined : resolveCommand(token, descriptors);
        if (descriptor !== undefined && token !== undefined) {
            const argumentsText = line.slice(1 + token.length).replace(/^[^\S \t\r\n]/u, ' ');
            line = `/${descriptor.name}${argumentsText}`;
        }
        const parsed = parseCommand(line);
        if (parsed === undefined) {
            return token === undefined ? { kind: 'not-a-command' } : { kind: 'unknown' };
        }
        if (this.options?.sidePane) {
            if (!descriptor)
                return this.lookupSkill(agent, parsed.name, signal);
            const reason = this.sideRestriction(agent, descriptor, true);
            if (reason)
                return { kind: 'executed', text: reason, outcome: 'error' };
        }
        const officialPlan = descriptor !== undefined && builtinCommandName(descriptor) === 'plan';
        const before = officialPlan && agent.ctx !== undefined ? planStatusFor(agent.ctx, agent) : undefined;
        const input = parsed.rawInput.trim();
        if (officialPlan && input === '' && prepareAttachments === undefined) {
            if (before === undefined) {
                return { kind: 'executed', outcome: 'error', text: t('cmd.plan.unavailable') };
            }
            if (before.pending ?? before.active)
                line = `/${parsed.name} off`;
        }
        const run = async (attachments) => {
            const outcome = commandOutcome(await ctx.commands.execute(agent, line, attachments, signal));
            if (!officialPlan || outcome.kind !== 'executed')
                return outcome;
            if (input === 'off' && attachments.length > 0) {
                return { ...outcome, text: t('cmd.plan.off_attachments') };
            }
            if (outcome.outcome !== 'success')
                return outcome;
            const after = agent.ctx === undefined ? undefined : planStatusFor(agent.ctx, agent);
            if (after === undefined)
                return outcome;
            const key = after.pending === true ? 'entering'
                : after.pending === false ? 'leaving'
                    : before?.pending === true && !after.active ? 'entry_cancelled'
                        : before?.pending === false && after.active ? 'exit_cancelled'
                            : after.active ? 'on' : 'off';
            return { ...outcome, text: t(`cmd.plan.${key}`) };
        };
        const registered = descriptor !== undefined;
        if (registered && prepareAttachments !== undefined) {
            if (descriptor.input?.attachments !== true) {
                return { kind: 'executed', outcome: 'error', text: `/${parsed.name} ${uiLocale() === 'zh' ? '不接受附件' : 'does not accept attachments'}` };
            }
            let attachments;
            try {
                attachments = await prepareAttachments(signal);
                signal.throwIfAborted();
                // A scoped preset can change while the file store is writing.
                if (ctx.commands.list(agent).find(cmd => cmd.name === descriptor.name) !== descriptor) {
                    throw new Error(uiLocale() === 'zh' ? '可用命令已变化，请重新提交' : 'Commands changed. Submit again.');
                }
            }
            catch (error) {
                return { kind: 'executed', outcome: 'error', text: error instanceof Error ? error.message : String(error) };
            }
            return run(attachments);
        }
        // 无参 `/permission` 的裸装饰 —— 推送 permission picker 控制事件；
        // 任何带参 `/permission` 仍 fall through 给官方 handler。
        const officialPermission = descriptor !== undefined && builtinCommandName(descriptor) === 'permission';
        if (officialPermission && parsed.rawInput.trim().length === 0 && this.options !== null) {
            this.pushControl(this.options.permissionPickerEvent());
            return { kind: 'executed' };
        }
        // `/model <name> [effort]` 带参直切拦截 —— 两词参数
        // 在本臂解析（>2 词给用法提示），provider 定位与 effort 枚举校验在
        // lifecycle 注入的回调（TS 动作侧，Rust 不持校验策略）；无参 fall
        // through 官方 handler（推扁平列表 picker）。applied 臂结算空手 ——
        // 应用反馈由 lane task 的 command_result 单一呈现（同因）。
        if (parsed.name === 'model' && this.options !== null) {
            const raw = parsed.rawInput.trim();
            if (raw.length > 0) {
                if (this.options.modelDirectSwitch === undefined) {
                    return { kind: 'executed', text: t('cmd.model.usage'), outcome: 'error' };
                }
                const parts = raw.split(/\s+/);
                if (parts.length > 2) {
                    return { kind: 'executed', text: t('cmd.model.usage'), outcome: 'error' };
                }
                const result = await this.options.modelDirectSwitch(parts[0], parts[1]);
                return result.status === 'applied'
                    ? { kind: 'executed' }
                    : {
                        kind: 'executed',
                        text: result.text,
                        ...(result.outcome === undefined ? {} : { outcome: result.outcome }),
                    };
            }
        }
        // `/effort [档位]` 全形态拦截 —— 无参推 effort 子阶段浮层（applied
        // 臂结算空手，面板即反馈）；带参原地改当前模型 effort。校验与中性提示
        // 均在注入回调内折好。
        if (parsed.name === 'effort' && this.options?.effortCommand !== undefined) {
            const raw = parsed.rawInput.trim();
            const result = await this.options.effortCommand(raw.length > 0 ? raw : undefined);
            return result.status === 'applied'
                ? { kind: 'executed' }
                : {
                    kind: 'executed',
                    text: result.text,
                    ...(result.outcome === undefined ? {} : { outcome: result.outcome }),
                };
        }
        if (parsed.name === 'reload' && this.options?.reloadSettings !== undefined) {
            if (parsed.rawInput.trim() !== '') {
                return { kind: 'executed', text: t('cmd.reload.usage'), outcome: 'error' };
            }
            return { kind: 'executed', ...this.options.reloadSettings() };
        }
        if (parsed.name === 'thinking' && this.options?.thinkingCommand !== undefined) {
            const raw = parsed.rawInput.trim().toLowerCase();
            if (raw !== '' && raw !== 'on' && raw !== 'off') {
                return { kind: 'executed', text: t('cmd.thinking.invalid'), outcome: 'error' };
            }
            const result = await this.options.thinkingCommand(raw || undefined);
            const outcome = result.outcome ?? (result.status === 'applied' ? 'success' : undefined);
            return { kind: 'executed', text: result.text, ...(outcome === undefined ? {} : { outcome }) };
        }
        // `/login [provider]` 与 `/logout [provider]` 拦截臂（/jump
        // 先例， registry 语义不变）。第二个词永按 provider 名解析、绝不
        // 当密钥值：未命中只回一行 error（login.unknown 文案不含
        // 任何用户输入插值）；命中多目标（同 provider 的账号/引用/flow/多方式）
        // 推列表让用户选，不猜、不全做（13e；交互「多方式先
        // 选择」）。`/logout` 无参开登出列表（登出目标集合）、带参按
        // 行 identity 直达删除（多目标先列表；执行器未接线维持 中性提示）。
        if ((parsed.name === 'login' || parsed.name === 'logout') && this.options !== null) {
            if (this.options.loginListingEvent === undefined) {
                return { kind: 'executed', text: t('login.unavailable'), outcome: 'error' };
            }
            const raw = parsed.rawInput.trim();
            if (raw.length === 0) {
                // mode 跟随实际打开的列表（登出列表未接线时 /logout 退开
                // 登录列表，Enter 路由随之走 loginBegin）。
                const useLogout = parsed.name === 'logout' && this.options.logoutListingEvent !== undefined;
                const event = useLogout ? await this.options.logoutListingEvent() : await this.options.loginListingEvent();
                this.pushLoginListing(event, useLogout ? 'logout' : 'login');
                return { kind: 'executed' };
            }
            if (parsed.name === 'logout') {
                // 带参登出按行 identity 路由的删除（多目标先列表让用户选，
                // 绝不猜）。执行器未接线（降级组合）→ 维持 的中性提示，绝不回显
                // 参数。
                if (this.options.logoutRun === undefined) {
                    return { kind: 'executed', text: t('login.unsupported') };
                }
                const event = this.options.logoutListingEvent !== undefined
                    ? await this.options.logoutListingEvent()
                    : await this.options.loginListingEvent();
                if (event.kind !== 'login_attempt') {
                    // 中性降级（ctx.authorization 缺失）：事件本身即一行 command_result。
                    this.pushControl(event);
                    return { kind: 'executed' };
                }
                const word = raw.split(/\s+/)[0].toLowerCase();
                const matches = matchLoginRowsByProvider(event, word);
                if (matches.length === 0) {
                    return { kind: 'executed', text: t('login.unknown'), outcome: 'error' };
                }
                if (matches.length > 1) {
                    // 多目标：先列出让用户选（面板即反馈，同帧不重复结算提示）。
                    this.pushLoginListing(event, 'logout');
                    return { kind: 'executed' };
                }
                // 单目标：执行器自己的 command_result 是唯一反馈（同因，结算空手）。
                await this.options.logoutRun(matches[0].id);
                return { kind: 'executed' };
            }
            const event = await this.options.loginListingEvent();
            if (event.kind !== 'login_attempt') {
                // 中性降级（ctx.authorization 缺失）：事件本身即一行 command_result。
                this.pushControl(event);
                return { kind: 'executed' };
            }
            const word = raw.split(/\s+/)[0].toLowerCase();
            // 登录按名解析不折叠方法：同一 provider 的每个方式都是独立入口，多命中
            // 先开列表让用户选（交互：多方式先选择，不猜）。
            const matches = matchLoginRowsByProvider(event, word, { foldMethods: false });
            if (matches.length === 0) {
                return { kind: 'executed', text: t('login.unknown'), outcome: 'error' };
            }
            // （2 的明示例外）：`deepseek` 一词**固定直达账号臂**
            // （startSignIn），不走「多目标先列出让用户选」；key 备选臂只从列表行
            // 进入。deepseek 是唯一有固定直达语义的 provider 名——「未知/provider
            // 解析」的一般规则不变松。账号行不在命中里（核对停用被摘/宿主缺席）时
            // 固定直达不生效：显式开可用行列表（key 行仍从列表行进入），绝不改投
            // 官方 key 行——包括通用规则命中单目标的局面。
            if (word === 'deepseek' && this.options.loginBegin !== undefined) {
                const accountMatches = matches.filter((row) => row.kind === 'account');
                // 账号方式不是唯一时沿用同一选择规则（不取第一种）：过滤列表让用户
                // 选——账号行当前只注册一种方式，这条分支为宿主将来扩充方式而守。
                if (accountMatches.length === 1) {
                    const accountRow = accountMatches[0];
                    if (this.options.loginBegin(accountRow.id) === 'started') {
                        // 尝试已受理：反馈由账号臂的快照帧单一呈现（同因，不结算文字）。
                        return { kind: 'executed' };
                    }
                    return { kind: 'executed', text: t('login.unsupported') };
                }
                // 无账号行（直达词不再指任何单一目标）或多个账号方式：开列表让用户
                // 选，初始可见集严格取本次命中的行（可见性由停用诊断与列表本身
                // 承担；key 行仍只从列表行进入）。
                this.pushLoginListing(loginListingWithFocus(event, word, matches.map((row) => row.id)));
                return { kind: 'executed' };
            }
            if (matches.length > 1) {
                // 多目标（多方式/多行）：先列出让用户选，初始可见集只用本次命中的
                // 行（精确 provider/label 语义，不混入子串同名 provider），光标落在
                // 第一行命中项；清空/编辑搜索即回到完整列表（行表与行身份不变）。
                this.pushLoginListing(loginListingWithFocus(event, word, matches.map((row) => row.id)));
                return { kind: 'executed' };
            }
            if (this.options.loginBegin === undefined) {
                return { kind: 'executed', text: t('login.unsupported') };
            }
            if (this.options.loginBegin(matches[0].id) === 'started') {
                // 尝试已受理：后续反馈由 LoginBridge 的快照帧单一呈现（同因，
                // 不再结算文字覆盖面板）。
                return { kind: 'executed' };
            }
            return { kind: 'executed', text: t('login.unsupported') };
        }
        if (parsed.name === 'steer' && this.options?.steerText !== undefined) {
            const text = parsed.rawInput.trim();
            if (text.length === 0) {
                return { kind: 'executed', text: t('cmd.steer.usage'), outcome: 'error' };
            }
            this.options.steerText(text);
            return { kind: 'executed', text: t('cmd.steer.done'), outcome: 'success' };
        }
        // rework: `/timeline` forwards one mode-guarded control request. The
        // Rust model checks the ACTUAL current screen mode (Minimal: hint, zero
        // write; Fullscreen: flip + persist action). TS does not know or cache the
        // live mode, so it must not return a fake success/error text.
        if (parsed.name === 'timeline' && this.options?.timelineToggleEvent !== undefined) {
            if (parsed.rawInput.trim().length > 0) {
                return { kind: 'executed', text: t('cmd.timeline.usage'), outcome: 'error' };
            }
            this.pushControl(this.options.timelineToggleEvent());
            return { kind: 'executed' };
        }
        // `/copy <N>` 带参拦截 —— N = 回合号；无参 fall
        // through 到官方 handler（最近 Assistant 回复）。非法参数给用法提示，
        // 零模型动作。
        if (parsed.name === 'copy' && this.options?.copyEvent !== undefined) {
            const raw = parsed.rawInput.trim();
            if (raw.length === 0) {
                this.pushControl(this.options.copyEvent());
                return { kind: 'executed', outcome: 'success' };
            }
            if (!/^\d+$/.test(raw)) {
                return { kind: 'executed', text: t('cmd.copy.usage'), outcome: 'error' };
            }
            // 回合范围折取由 TS 投影负责（提供 copyTurn 时）。返回不带
            // outcome 的 executed —— 结算空 text 的 command_result 会把折取反馈
            // （copy_result / 中性提示）覆盖成裸 ✓（与 /new 的 同因）。
            if (this.options.copyTurn !== undefined) {
                this.options.copyTurn(Number(raw));
                return { kind: 'executed' };
            }
            this.pushControl(this.options.copyEvent(Number(raw)));
            return { kind: 'executed', outcome: 'success' };
        }
        // `/fork [directive]` 带参拦截 —— directive
        // 作为子会话首提示词经 ghost 预填（Grok dispatch/session/fork.rs:223
        // 形态；dsh 以可编辑 ghost 预填，不自动发送）。无参走
        // 官方 handler（forkNow 原地分支）。解析/补全仍走官方 registry。
        // 尚无 turn/end 时，保留 forkNow 已推送的拒绝提示。
        if (parsed.name === 'fork' && this.options?.forkNow !== undefined) {
            const directive = parsed.rawInput.trim();
            if (this.options.forkNow(directive.length > 0 ? directive : undefined) === 'rejected') {
                return { kind: 'executed' };
            }
            return { kind: 'executed', text: t('cmd.fork.creating'), outcome: 'success' };
        }
        // `/new`（别名 `/clear`）拦截 ——
        // 决策与反馈全归宿主。此前经官方 execute 结算：handler 返回 `{kind:
        // 'success'}` 派生 outcome='success'，结算臂推空 text 的 command_result，
        // 把宿主在 handler 同步段推好的反馈覆盖成裸 ✓（空草稿臂 =「当前已是空白
        // 会话，无需新建」，新建臂 =「正在切换会话…」）。改回不带 outcome 的
        // executed（与无参 /permission 同形），宿主反馈原样呈现。
        if ((parsed.name === 'new' || parsed.name === 'clear') && this.options?.newSession !== undefined) {
            void this.options.newSession();
            return { kind: 'executed' };
        }
        // The diagnostic sheet supplies the command feedback.
        if (parsed.name === 'mcp' && this.options?.openMcp) {
            this.options.openMcp();
            return { kind: 'executed' };
        }
        if (parsed.name === 'doctor' && this.options?.doctorEvent !== undefined) {
            const report = await this.options.doctorEvent();
            if (report !== undefined)
                this.pushControl(report);
            return { kind: 'executed' };
        }
        // 同族：`/transcript` 拦截 —— 结算臂的「已请求全量转写」
        // （cmd.transcript.done + outcome）同样覆盖 Rust 的落地反馈（Fullscreen
        // 的「时间线即全量历史」指针 / Minimal 的「已打印 —— 向上滚动」打印态
        // 提示）。去掉结算反馈，让 Rust 单一呈现。
        if (parsed.name === 'transcript' && this.options?.transcriptEvent !== undefined) {
            this.pushControl(this.options.transcriptEvent());
            return { kind: 'executed' };
        }
        // 带参 `/permission <preset>` 仍经官方 execute（命令
        // 与 handler 语义不变）；仅把提示条文案包装为中文预设名（官方英文
        // 原文保留在 /细节）。官方 handler 报错时原样透传（错误语义不翻译）。
        if (officialPermission && parsed.rawInput.trim().length > 0) {
            const value = parsed.rawInput.trim().split(/\s+/)[0] ?? '';
            const permissionExecution = await ctx.commands.execute(agent, line, [], signal);
            if (permissionExecution === undefined)
                return { kind: 'unknown' };
            const permissionResult = permissionExecution.result;
            const officialKind = permissionResult !== null &&
                typeof permissionResult === 'object' &&
                permissionResult.kind === 'error'
                ? 'error'
                : 'success';
            if (officialKind === 'error') {
                const officialText = permissionResult !== null &&
                    typeof permissionResult === 'object' &&
                    typeof permissionResult.text === 'string'
                    ? permissionResult.text
                    : undefined;
                return {
                    kind: 'executed',
                    ...(officialText === undefined ? {} : { text: officialText }),
                    outcome: 'error',
                };
            }
            return {
                kind: 'executed',
                text: permissionApplyHintText(value, officialPermissionName(agent, value)),
                outcome: 'success',
            };
        }
        if (!registered)
            return this.lookupSkill(agent, parsed.name, signal);
        return run([]);
    }
    async lookupSkill(agent, name, signal) {
        const seams = this.skillSeams;
        const skillSeamPresent = seams !== null && (seams.skills !== undefined || seams.agentPresets !== undefined);
        if (!skillSeamPresent)
            return { kind: 'unknown' };
        try {
            const skill = await resolveUserInvocableSkill(seams, agent, name, signal);
            // A successful lookup with no skill / a non-user-invocable skill is
            // true unknown; a rejected lookup is an unavailable capability, not
            // proof of absence (the composer must keep the user's draft).
            if (skill !== undefined)
                return { kind: 'skill', name: skill.name };
            return { kind: 'unknown' };
        }
        catch (error) {
            const reason = error instanceof Error ? error.message : String(error);
            this.options?.skillCatalogWarn?.(`[dsh-build-tui] skill lookup unavailable: ${reason}`);
            return { kind: 'skill-unavailable', reason };
        }
    }
}
export { commandToDto, permissionPresetDisplayName, permissionApplyHintText } from './commands/catalog.js';
//# sourceMappingURL=commands.js.map