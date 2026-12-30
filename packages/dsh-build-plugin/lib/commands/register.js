import { runDiffCommand } from '../runtime/diff-catalog.js';
import { renameSession } from '../runtime/team-session.js';
import { t } from '../i18n.js';
import { SIDE_OPERATIONS } from './catalog.js';
export function registerTuiCommands(registerCommand, agent, options, cwd, onExit, pushControl, pushLoginListing) {
    // `/quit` 是 `/exit` 的第二个名字。注册表没有 alias，按
    // `/fullscreen`+`/full` 的双注册模式让两个 token 各自进入 registry、共享
    // 同一 handler —— 菜单发现与执行同源，Rust 不持命令名子集。
    const exitHandler = () => {
        onExit();
        return { kind: 'success' };
    };
    for (const name of ['exit', 'quit']) {
        registerCommand({
            name,
            description: t('cmd.exit.desc'),
            handler: exitHandler,
        });
    }
    if (options !== null) {
        registerCommand({
            name: 'diff',
            description: t('cmd.diff.desc'),
            input: { hint: '[path] [--staged]' },
            handler: invocation => runDiffCommand(agent.session, cwd(), invocation?.rawInput ?? '', pushControl, invocation?.signal),
        });
        // 契约：mode switch 与配置 picker 都通过同一 registry。
        // `/full` 是 `/fullscreen` 的第二个名字（Grok 同一模式
        // 切换）。DSH 注册表没有 alias，按 `/new`+`/clear` 的双注册模式让两个
        // token 各自进入 registry、共享同一 handler —— 补全与执行因此天然
        // 同源，Rust 不持命令名子集，也不另建模式状态。
        const switchScreenMode = (mode) => () => {
            pushControl(options.screenModeEvent(mode));
            return { kind: 'success', text: t(`cmd.${mode}.done`) };
        };
        if (options.openMcp)
            registerCommand({
                name: 'mcp', description: t('cmd.mcp.desc'), submitBare: true,
                handler: () => { options.openMcp?.(); return { kind: 'success' }; },
            });
        const openAgentPreset = options.openAgentPreset;
        if (openAgentPreset !== undefined) {
            registerCommand({
                name: 'preset',
                description: t('preset.command'),
                handler: async () => {
                    await openAgentPreset();
                    return { kind: 'success' };
                },
            });
        }
        const fullscreenHandler = switchScreenMode('fullscreen');
        for (const name of ['fullscreen', 'full']) {
            registerCommand({
                name,
                description: t('cmd.fullscreen.desc'),
                handler: fullscreenHandler,
            });
        }
        registerCommand({
            name: 'minimal',
            description: t('cmd.minimal.desc'),
            handler: switchScreenMode('minimal'),
        });
        registerCommand({
            name: 'expand',
            sideScope: 'tool',
            description: t(options.sidePane ? 'cmd.expand.side' : 'cmd.expand.desc'),
            handler: () => {
                pushControl(options.expandEvent());
                // Rust is authoritative about the outcome (appended vs "no
                // expandable object"): it shows the feedback via the command-hint
                // surface, so a fixed success text here would only mislead when
                // nothing was expandable.
                return { kind: 'success' };
            },
        });
        registerCommand({
            name: 'display',
            description: t('cmd.display.desc'),
            handler: () => {
                pushControl(options.displayPickerEvent());
                // 打开反馈静默化 —— 面板即反馈，不再多发
                // 一条 hint（多余提示挤占提示条）。
                return { kind: 'success' };
            },
        });
        for (const name of ['status', 'statusline']) {
            registerCommand({
                name,
                description: t('cmd.statusline.desc'),
                handler: () => {
                    pushControl(options.statusPickerEvent());
                    // 打开反馈静默化（面板即反馈）。
                    return { kind: 'success' };
                },
            });
        }
        const reloadSettings = options.reloadSettings;
        if (reloadSettings !== undefined) {
            registerCommand({
                name: 'reload',
                description: t('cmd.reload.desc'),
                handler: () => {
                    const result = reloadSettings();
                    return { kind: result.outcome === 'success' ? 'success' : 'error', text: result.text };
                },
            });
        }
        registerCommand({
            name: 'usage',
            description: t('cmd.usage.desc'),
            handler: () => {
                if (options.usageEvent === undefined) {
                    return { kind: 'error', text: t('cmd.usage.unavailable') };
                }
                pushControl(options.usageEvent());
                // 面板即反馈（与 /display /statusline 同）。
                return { kind: 'success' };
            },
        });
        // /fork 取最近的 turn/end，结束原因不限。时间线 f 只允许成功回合。
        // 命令参数由 execute 传给子会话作为可编辑、未发送的草稿。
        // `/fork` 裸 Enter 立即执行。fork 只带
        // input hint 时，菜单 Enter 走 grok 带参链（token 补全尾随空格 → 菜单
        // 保持等参数、永不提交）：裸 Enter 零反馈，"/fork " 草稿滞留 composer，
        // 其后任意「Esc→Enter / 续打→Enter」把迟到的 fork 补执行（
        // FS-/FS-NEW「补执行/迟到 fork」根因）。submitBare 走 overlay
        // （宿主 normalizeDefinition 会剥掉 register 上的未知字段，与
        // permission 同一注入面；见 install() 尾部）；链式等参只对「已带参
        // 文本」生效，裸 token 即时提交、宿主管（不变）。
        registerCommand({
            name: 'fork',
            description: t('cmd.fork.desc'),
            input: { hint: t('cmd.fork.hint') },
            handler: () => {
                if (options.forkNow === undefined) {
                    return { kind: 'error', text: t('cmd.fork.unavailable') };
                }
                // 缺少 turn/end 时保留同步拒绝提示。
                if (options.forkNow() === 'rejected') {
                    return { kind: 'error', text: t('fork.no_boundary') };
                }
                return { kind: 'success', text: t('cmd.fork.creating') };
            },
        });
        registerCommand({
            name: 'rewind',
            description: t('cmd.rewind.desc'),
            handler: () => {
                pushControl(options.rewindPickerEvent());
                return { kind: 'success' };
            },
        });
        registerCommand({
            name: 'undo',
            description: t('cmd.undo.desc'),
            handler: () => {
                pushControl(options.rewindPickerEvent());
                return { kind: 'success' };
            },
        });
        registerCommand({
            name: 'timeline',
            description: t('cmd.timeline.desc'),
            submitBare: true,
            handler: () => {
                // rework: Rust owns the actual-mode guard and all visible
                // feedback. The command handler only forwards the one control
                // request; a fake success/error text here would bypass the live
                // screen-mode fact and claim an outcome TS cannot know.
                if (options.timelineToggleEvent !== undefined) {
                    pushControl(options.timelineToggleEvent());
                }
                return { kind: 'success' };
            },
        });
        if (options.openAuxiliary)
            registerCommand({
                name: 'aux-model', description: t('cmd.aux-model.desc'), submitBare: true,
                handler: () => { options.openAuxiliary?.(); return { kind: 'success' }; },
            });
        // `/model [name] [effort]` —— 无参推扁平列表
        // picker（全目录条目 + provider 行元数据）；带参在 execute 拦截臂
        // 直切（与 /jump /fork 同款， registry 语义不变：解析/补全仍
        // 走官方 registry）。submitBare 走 overlay（见 install 尾部）：
        // 裸 token Enter 即时提交开浮层，不再链式悬挂等参数。
        registerCommand({
            name: 'model',
            sideScope: 'session',
            description: t('cmd.model.desc'),
            input: { hint: t('cmd.model.hint') },
            submitBare: true,
            handler: async () => {
                const picker = await options.modelPickerEvent();
                if (picker)
                    pushControl(picker);
                return { kind: 'success' };
            },
        });
        // `/effort [档位]` —— 独立 effort 入口。无参进 effort 子阶段
        // （当前模型非 reasoning 给中性提示）；带参原地改（校验同直切）。
        // 全形态在 execute 拦截臂（handler 无参签名看不到参数，/steer
        // 同款兜底）；submitBare：裸 token Enter 即时提交开浮层。
        registerCommand({
            name: 'effort',
            sideScope: 'session',
            description: t('cmd.effort.desc'),
            input: { hint: t('cmd.effort.hint') },
            submitBare: true,
            handler: () => ({ kind: 'error', text: t('cmd.effort.usage') }),
        });
        if (options.thinkingCommand !== undefined) {
            // 用户级思考默认展开态。`on` = 展开、
            // `off` = 收起（标题仍可见，不隐藏内容语义）。裸 token 即时提交并给
            // 用法/当前值；全形态在 execute 拦截臂（handler 看不到参数）。
            registerCommand({
                name: 'thinking',
                description: t('cmd.thinking.desc'),
                input: { hint: 'on|off' },
                submitBare: true,
                handler: async () => {
                    const result = await options.thinkingCommand(undefined);
                    return {
                        kind: result.status === 'applied' ? 'success' : 'error',
                        ...(result.text.length > 0 ? { text: result.text } : {}),
                    };
                },
            });
        }
        if (options.todoEvent !== undefined)
            registerCommand({
                name: 'todo',
                description: t('cmd.todo.desc'),
                handler: () => {
                    // The sheet itself is the feedback (same silent-open contract as
                    // /display and /statusline).
                    pushControl(options.todoEvent());
                    return { kind: 'success' };
                },
            });
        if (options.queueEvent !== undefined)
            registerCommand({
                name: 'queue',
                sideScope: 'queue',
                description: t('cmd.queue.desc'),
                handler: () => {
                    // an empty queue is a receipt, not a panel. The snapshot is
                    // the single authority on emptiness (staged + host rows alike).
                    const event = options.queueEvent();
                    if (event === undefined) {
                        return { kind: 'error', text: t('cmd.queue.empty') };
                    }
                    pushControl(event);
                    // The panel itself is the feedback (same silent-open contract as
                    // /display and /statusline). A toast here would cover the queue's
                    // own live notices (e.g. "editing queue entry") in the hint row.
                    return { kind: 'success' };
                },
            });
        const openSide = options.openSide;
        if (openSide)
            for (const name of ['side', 'btw']) {
                registerCommand({
                    name,
                    sideScope: 'lifecycle',
                    submitBare: true,
                    input: { hint: 'close | new' },
                    description: t('cmd.side.desc'),
                    recordInput: false,
                    handler: invocation => {
                        const input = invocation?.rawInput.trim() ?? '';
                        if (input && !SIDE_OPERATIONS.some(operation => operation === input))
                            return { kind: 'error', text: t('side.usage') };
                        openSide(input, '/' + name + (input ? ' ' + input : ''));
                        return { kind: 'success' };
                    },
                });
            }
        const closeShell = options.closeShell;
        if (closeShell !== undefined)
            registerCommand({
                name: 'shell',
                description: t('cmd.shell.desc'),
                input: { hint: 'close' },
                submitBare: true,
                handler: async (invocation) => {
                    if (invocation?.agent !== agent || invocation.rawInput.trim() !== 'close') {
                        return { kind: 'error', text: t('terminal.usage') };
                    }
                    return { kind: 'success', text: t(await closeShell() ? 'terminal.closed' : 'terminal.none') };
                },
            });
        // `/tasks` 打开 Tasks 工作面（registry 语义；Minimal
        // 无 Ctrl+G，slash 命令是可发现入口）。
        registerCommand({
            name: 'rename',
            description: t('cmd.rename.desc'),
            input: { hint: t('cmd.rename.hint') },
            recordInput: false,
            handler: async (invocation) => {
                if (invocation === undefined || invocation.rawInput.trim().length === 0) {
                    return { kind: 'error', text: t('cmd.rename.usage') };
                }
                try {
                    const target = invocation.agent;
                    const title = await renameSession(target.ctx, target.session, invocation.rawInput);
                    return { kind: 'success', text: t('cmd.rename.done', { title }) };
                }
                catch (error) {
                    return { kind: 'error', text: error instanceof Error ? error.message : String(error) };
                }
            },
        });
        if (options.tasksEvent !== undefined)
            registerCommand({
                name: 'team',
                description: t('cmd.tasks.desc'),
                input: { hint: 'on' },
                submitBare: true,
                takesOverInput: true,
                handler: async (invocation) => {
                    const input = invocation?.rawInput.trim() ?? '';
                    if (input !== '' && input !== 'on')
                        return { kind: 'error', text: t('team.usage') };
                    pushControl(options.tasksEvent());
                    if (input === 'on')
                        await options.enableTeam?.();
                    return { kind: 'success' };
                },
            });
        if (options.copyEvent !== undefined)
            registerCommand({
                name: 'copy',
                sideScope: 'session',
                description: t('cmd.copy.desc'),
                input: { hint: '[N]' },
                handler: () => {
                    pushControl(options.copyEvent());
                    return { kind: 'success' };
                },
            });
        if (options.canSteer)
            registerCommand({
                name: 'steer',
                sideScope: 'steer',
                description: t('cmd.steer.desc'),
                input: { hint: t('cmd.steer.hint') },
                handler: () => ({ kind: 'error', text: t('cmd.steer.usage') }),
            });
        // `/transcript` 全量转写逃逸面（registry
        // 语义；Minimal 下 Rust print-once 输出，Fullscreen 由 Rust 给中性
        // 指引 —— 时间线即全量历史）。
        if (options.transcriptEvent !== undefined)
            registerCommand({
                name: 'transcript',
                sideScope: 'session',
                description: t('cmd.transcript.desc'),
                handler: () => {
                    pushControl(options.transcriptEvent());
                    return options.sidePane ? { kind: 'success' } : { kind: 'success', text: t('cmd.transcript.done') };
                },
            });
        if (options.doctorEvent !== undefined)
            registerCommand({
                name: 'doctor',
                sideScope: 'session',
                description: t('cmd.doctor.desc'),
                submitBare: true,
                handler: async () => {
                    const report = await options.doctorEvent();
                    if (report !== undefined)
                        pushControl(report);
                    return { kind: 'success' };
                },
            });
        const openWorkspace = options.openWorkspace;
        if (openWorkspace && !options.sidePane) {
            registerCommand({
                name: 'workspace',
                description: t('cmd.workspace.desc'),
                handler: async () => {
                    await openWorkspace();
                    return { kind: 'success' };
                },
            });
        }
        if (options.resumePickerEvent !== undefined) {
            const openSessionPicker = async () => {
                const hint = options.resumeGuardHint?.() ?? null;
                if (hint !== null)
                    return { kind: 'error', text: hint };
                const frame = await options.resumePickerEvent().catch(error => {
                    // Closing or replacing a picker retires the read silently. A real
                    // failure still follows the command's error path.
                    if (!(error instanceof DOMException && error.name === 'AbortError'))
                        throw error;
                });
                if (frame)
                    pushControl(frame);
                return { kind: 'success' };
            };
            for (const alias of ['resume', 'sessions']) {
                registerCommand({
                    name: alias,
                    description: t('cmd.resume.desc'),
                    handler: openSessionPicker,
                });
            }
        }
        // `/login` `/logout`（registry 语义，无第二命令路径）。
        // `recordInput: false` 是硬约束：第二个词可能是误粘的
        // 密钥，宿主的 command/run·done 载荷不得携带原文。takesOverInput 经
        // install 尾部的 OVERLAY_TAKES_OVER_INPUT_COMMANDS 生效（宿主
        // normalizeDefinition 剥掉 register 上的展示元数据）。无参路径推各自
        // 的 listing（/logout 开登出目标集合，未接线退登录列表）；
        // 全部形态在 execute 拦截臂（/jump 先例），handler 只是无参兜底。
        if (options.loginListingEvent !== undefined) {
            registerCommand({
                name: 'login',
                description: t('cmd.login.desc'),
                input: { hint: '[provider]' },
                recordInput: false,
                handler: async () => {
                    const event = await options.loginListingEvent();
                    pushLoginListing(event);
                    return { kind: 'success' };
                },
            });
            registerCommand({
                name: 'logout',
                description: t('cmd.logout.desc'),
                recordInput: false,
                handler: async () => {
                    // 无参开登出列表（登出目标集合）；登出列表未接线（降级
                    // 组合）时退回登录列表（行为）。mode 跟随实际打开的列表。
                    const logoutWired = options.logoutListingEvent !== undefined;
                    const event = logoutWired
                        ? await options.logoutListingEvent()
                        : await options.loginListingEvent();
                    pushLoginListing(event, logoutWired ? 'logout' : 'login');
                    return { kind: 'success' };
                },
            });
        }
        // （四）：`/new`（别名 `/clear`）—— 新会话入口从
        // `/resume` 的「新建会话」行改为独立命令（与 Grok 一致：`/resume` 只
        // 打开列表，新建是 `/new`）。DSH 命令注册表不支持 alias，因此每个
        // token 各自 register、共享同一 handler；各自都有 list/execute 语义。
        if (options.newSession !== undefined) {
            for (const alias of ['new', 'clear']) {
                registerCommand({
                    name: alias,
                    description: t('cmd.new.desc'),
                    handler: () => {
                        void options.newSession();
                        return { kind: 'success' };
                    },
                });
            }
        }
        // （七）：`/settings`（别名 `/config`、
        // `/preferences`、`/prefs`，与 Grok 同一组 token）—— 打开设置浮层。
        // 注册表不支持 alias，故每个 token 各自注册、共享同一 handler。
        if (options.settingsPickerEvent !== undefined) {
            for (const alias of ['settings', 'config', 'preferences', 'prefs']) {
                registerCommand({
                    name: alias,
                    description: t('cmd.settings.desc'),
                    handler: () => {
                        pushControl(options.settingsPickerEvent());
                        return { kind: 'success' };
                    },
                });
            }
        }
    }
}
//# sourceMappingURL=register.js.map