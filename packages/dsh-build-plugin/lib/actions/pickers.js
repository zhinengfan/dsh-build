import { deliveryAllowed, deliveryToken } from '../runtime/session-transition.js';
import { buildPermissionPickerEvent, buildPermissionPresetsEvent } from '../pickers.js';
import { pushCommandResult } from '../lifecycle.js';
import { pushControlNew } from '../runtime/window-control.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { currentLiveEntryOf } from '../runtime/state.js';
import { t } from '../i18n.js';
import { commitSettings, isSettingsConflict, settingsSurfaceToken } from '../config/settings-commit.js';
import { handleConfigSave, saveProfileSettings } from './config.js';
import { handleAuxiliaryAction } from '../runtime/auxiliary-panel.js';
import { applyAgentPreset, pushAgentPreset } from '../runtime/agent-preset.js';
export function handlePickerAction(ctx, state, logger, action) {
    switch (action.type) {
        case 'permission-confirm': {
            // 危险确认的第二 Enter 送 TS 复验。Rust
            // 的本地代际快筛只对照**最后投递**的环 DTO —— catalog 已变而 control
            // 尚未被 Rust 消费的窗口里，旧值可过 Rust 门。这里在提交官方命令前
            // 现读宿主活面重验武装 token（值 + 代际），并沿用 command-submit 的
            // deliveryToken 所有权模式（generation + identity + agent 核对）。
            if (state.disposed || state.inputStopped)
                return true;
            const confirmEntry = currentLiveEntryOf(state);
            const confirmBridge = confirmEntry?.commandBridge ?? null;
            if (confirmEntry === null || confirmBridge === null)
                return true;
            const commands = ctx.get('commands');
            if (commands === undefined)
                return true;
            const pp = ctx.get('permissionPresets');
            const refuseStaleConfirm = () => {
                pushCommandResult(state, t('permission.confirm_stale'), 'warning');
                // 重推列表（确认面已随 emit 关闭）：回到最新目录的下拉（服务缺失
                // 时 buildPermissionPickerEvent 给 command_result 说明，不崩）。
                pushControlNew(state, buildPermissionPickerEvent(ctx, state));
            };
            // 复验 ①（代际半边）：武装后目录重推过（catalog-changed / 环重建）→
            // 旧确认作废。这一步闭合「目录已变、control 在途」的 Rust 盲窗。
            if (pp === undefined || action.revision !== state.permissionCatalogRevision) {
                refuseStaleConfirm();
                return true;
            }
            const session = confirmEntry.session;
            // 复验 ②（当前值半边）：session 必须仍可现读（会话中途不可用 → 一律
            // 拒绝，fail-closed），且现读值必须等于武装时刻的环可见 current
            //（XF-C， follow-up：事件外漂移 —— 无
            // catalog-changed 因此代纪不动的 selection 变化 —— 在这里也
            // fail-closed，纵深防御）。
            if (session === null) {
                refuseStaleConfirm();
                return true;
            }
            try {
                if (pp.current(session) !== action.armedCurrent) {
                    refuseStaleConfirm();
                    return true;
                }
            }
            catch {
                refuseStaleConfirm();
                return true;
            }
            // 复验 ③（危险等级与在场性）：武装值必须仍在 catalog（合法切换目标），
            // 且执行包仍是 danger-full-access —— 用户确认的是这个等级；目录已把
            // 它改掉 → 确认对象不复存在，不作数。
            const stillListed = pp.catalog().options.some((o) => o.value === action.preset);
            const spec = (() => {
                try {
                    return pp.resolve(action.preset);
                }
                catch {
                    return undefined;
                }
            })();
            if (!stillListed || spec?.sandbox !== 'danger-full-access') {
                refuseStaleConfirm();
                return true;
            }
            // 复验通过：提交官方命令（唯一写通道，保 command）。
            const commandToken = deliveryToken(state);
            const agent = confirmEntry.handle.agent;
            const line = `/permission ${action.preset}`;
            void (async () => {
                const outcome = await confirmBridge.execute({ commands }, agent, line);
                if (!deliveryAllowed(state, commandToken)) {
                    logger.warn(`[dsh-build-tui] permission-confirm dropped: generation no longer current (${line})`);
                    return;
                }
                // 与 command-submit 的 /permission 臂同款：应用后重推环数据面
                //（Rust 环 current 随官方生效值校正）。
                const presets = buildPermissionPresetsEvent(ctx, state);
                if (presets !== null)
                    pushControlNew(state, presets);
                if (outcome.kind === 'executed'
                    && (outcome.text !== undefined
                        || outcome.outcome === 'error'
                        || outcome.outcome === 'warning')) {
                    pushCommandResult(state, outcome.text ?? '', outcome.outcome);
                }
                logger.info(`[dsh-build-tui] command executed: ${line} (danger confirm re-verified)`);
            })();
            break;
        }
        case 'login-select':
        case 'login-answer':
        case 'login-cancel':
        case 'login-close': {
            // 四个 login action 接上 LoginBridge（骨架臂 → 实体）。
            // 合同 §2.1：revision 不匹配的动作整帧丢弃、不结算当前尝试 —— 判据
            // 是最后**推送**的 login_attempt 帧 revision（listing 与尝试相
            // 帧共用同一指针：LoginBridge 的注入 pushControl 经
            // advanceLoginRevision 写回）。
            const loginBridge = currentLiveEntryOf(state)?.commandBridge ?? null;
            if (state.disposed || loginBridge === null)
                return true;
            if (action.revision !== loginBridge.loginRevision)
                return true;
            switch (action.type) {
                case 'login-select':
                    // Enter 路由跟随实际打开的列表（CommandBridge 推帧时记下
                    // mode）——logout 列表的行进登出执行器，login 列表的行走 loginBegin。
                    // 行身份两表共用同一套（loginRowId），路由不解释 id 内容。
                    // logout 臂经 runLogoutFromListing——执行后把已打
                    // 开的列表刷新为新的全量快照（revision 递增），旧「已登录」行不滞留。
                    if (loginBridge.loginListingMode === 'logout') {
                        void loginBridge.runLogoutFromListing(action.rowId);
                    }
                    else {
                        loginBridge.loginBegin?.(action.rowId);
                    }
                    break;
                case 'login-answer':
                    // 唯一允许携带明文的通道（合同 §2.2）：值只进桥的 prompt
                    // resolver（answer 内用后即弃），绝不进日志/事件/command_result。
                    loginBridge.loginBridge?.answer(action.value);
                    break;
                case 'login-cancel':
                    // prompting 相 = 拒答（AuthorizationDeclinedError → 宿主结算
                    // cancelled）；waiting_browser/completing 相 = seam cancel(key)。
                    loginBridge.loginBridge?.cancel();
                    break;
                case 'login-close':
                    // listing 的 Esc：只关层，零状态变化（在飞尝试不受影响，合同 §2）。
                    break;
            }
            return true;
        }
        case 'timeline-toggle': {
            if (state.native === null || !state.tuiReady || typeof action.values?.showTimeline !== 'boolean')
                return true;
            const token = settingsSurfaceToken(state, action);
            if (token === null)
                return true;
            commitSettings(state, { ...action, scope: 'user', patch: { showTimeline: action.values.showTimeline } }, token, (result) => {
                if (result.unconfirmed) {
                    pushCommandResult(state, t('settings.unconfirmed'), 'warning');
                    if (result.pending)
                        return;
                }
                const outcome = result.saved.showTimeline === undefined ? 'failed' : 'saved';
                if (outcome === 'failed' && !result.unconfirmed) {
                    pushCommandResult(state, t(isSettingsConflict(result.error) ? 'settings.conflict' : 'cmd.timeline.failed'), 'error');
                }
                pushControlNew(state, {
                    seq: RESYNC_CONTROL_SEQ,
                    kind: 'timeline_result',
                    payload: { outcome, enabled: state.showTimelineEffective ?? false, requestId: action.requestId },
                    control: true,
                });
            });
            break;
        }
        case 'config-save':
            handleConfigSave(ctx, state, action);
            break;
        case 'auxiliary-preview':
        case 'auxiliary-apply':
        case 'auxiliary-refresh':
        case 'auxiliary-close':
            handleAuxiliaryAction(state, action, saveProfileSettings);
            break;
        case 'account-balance-refresh':
            state.accountBalance?.refresh(true);
            break;
        default:
            return false;
    }
    return true;
}
export function handleAgentPresetAction(ctx, state, action, agent) {
    if (action.type === 'agent-preset-open') {
        const window = state.deliveredWindow;
        if (agent !== null && window?.sessionId === agent.id
            && action.sessionId === window.sessionId && action.generation === window.generation) {
            if (action.scope === 'default') {
                if (settingsSurfaceToken(state, action) === null)
                    return true;
                if (action.revision !== state.settingsRevision) {
                    pushControlNew(state, {
                        seq: RESYNC_CONTROL_SEQ,
                        kind: 'agent_preset_open_failed',
                        control: true,
                        payload: { requestId: action.requestId, message: t('settings.conflict') },
                    });
                }
                else {
                    void pushAgentPreset(ctx, state, agent, { settingsRequest: action.requestId });
                }
            }
            else {
                void pushAgentPreset(ctx, state, agent, 'picker');
            }
        }
        return true;
    }
    if (action.type === 'agent-preset-apply') {
        if (action.scope === 'default' && settingsSurfaceToken(state, action) === null)
            return true;
        applyAgentPreset(ctx, state, action);
        return true;
    }
    return false;
}
//# sourceMappingURL=pickers.js.map