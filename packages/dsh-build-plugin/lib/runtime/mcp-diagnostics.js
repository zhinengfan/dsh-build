import { createHash } from 'node:crypto';
import { cleanDisplayText } from './change-safety.js';
import { diagnosticLimit, diagnosticText, sensitiveDiagnostic } from './model-diagnostics.js';
import { uiLocale } from '../i18n.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { pushControlNew } from './window-control.js';
const say = (zh, en) => (uiLocale() === 'zh' ? zh : en);
// Transport errors can contain complete response bodies, headers and command lines.
// Extract known causes without copying the untrusted surrounding text.
function cause(raw) {
    const text = raw instanceof Error ? raw.message : typeof raw === 'string' ? raw : '';
    if (text.length > diagnosticLimit)
        return say('宿主返回错误', 'Host reported an error');
    const lower = text.toLowerCase();
    const after = (part) => {
        const at = lower.indexOf(part);
        return at < 0 ? '' : lower.slice(at + part.length);
    };
    const rules = [
        [/ECONNREFUSED|connection refused/i, '服务拒绝连接', 'Connection refused'],
        [/ENOENT/i, '找不到可执行文件', 'Executable not found'],
        [/command/, '找不到可执行文件', 'Executable not found', after('not found')],
        [/ENOTFOUND|EAI_AGAIN/i, '无法解析主机名', 'DNS lookup failed'],
        [/time.?out|timed out|deadline/i, '超时', 'Timed out'],
        [/missing credential/i, '缺少凭据', 'Missing credential'],
        [/missing|not configured|not found|unavailable/, '缺少凭据', 'Missing credential', after('credential')],
        [/expired|invalid_grant/i, '授权已过期', 'Authorization expired'],
        [/scope/i, '授权范围不足', 'Insufficient authorization scope'],
        [/rejected|401|403|unauthori|forbidden/i, '授权被拒绝', 'Authorization rejected'],
        [/closed|EPIPE|ECONNRESET/i, '连接已关闭', 'Connection closed'],
        [/fetch failed|network/i, '网络请求失败', 'Network request failed'],
        [/cleanup|unclosed/i, '清理未完成', 'Incomplete cleanup'],
    ];
    for (const [rx, zh, en, source = text] of rules)
        if (rx.test(source))
            return say(zh, en);
    const code = text.match(/\b(?:MCP_(?:CONNECTION_CLOSED|TIMEOUT|CREDENTIALS_UNAVAILABLE|CREDENTIAL_NOT_FOUND|INSTRUCTIONS_TOO_LARGE|TOOL_REGISTRATION_FAILED|AUTHORIZATION_REQUIRED|OAUTH_FAILED)|HTTP [1-5]\d{2}|JSON-RPC error -?\d{1,6})\b/)?.[0];
    return code ?? say('宿主返回错误', 'Host reported an error');
}
function identifier(value) {
    return value.length <= 128 && /^[\p{L}\p{N}_./-]{1,128}$/u.test(value)
        && !value.includes('//') && !sensitiveDiagnostic(value) ? value : '[…]';
}
function presentResult(result) {
    const phase = result.ok
        ? say('连接与工具目录', 'Connect and list')
        : result.stage === 'list'
            ? 'tools/list'
            : say('连接', 'Connect');
    const cleanup = !result.closeConfirmed
        ? say('关闭未确认', 'Close unconfirmed')
        : result.cleanupError
            ? say('清理失败', 'Cleanup failed')
            : say('清理完成', 'Cleanup complete');
    const count = result.ok ? result.toolNames.length : 0;
    const summary = result.ok
        ? say('测试通过', 'Test passed') +
            ' · ' +
            result.toolNames.length +
            (result.truncated ? '+' : '') +
            say(' 个工具', count === 1 && !result.truncated ? ' tool' : ' tools')
        : phase + ' · ' + cause(result.message);
    return {
        summary: [summary, result.durationMs + ' ms', (!result.closeConfirmed || result.cleanupError) && cleanup]
            .filter(Boolean)
            .join(' · '),
        detail: [
            phase,
            summary,
            result.durationMs + ' ms',
            cleanup,
            result.cleanupError && cause(result.cleanupError),
            result.ok &&
                result.serverInfo &&
                [identifier(result.serverInfo.name), identifier(result.serverInfo.version)].join(' '),
            result.ok && result.truncated && say('工具目录已截断', 'Tool listing truncated'),
            ...(result.ok ? result.toolNames.map(identifier) : []),
        ]
            .filter(Boolean)
            .join('\n'),
    };
}
function describe({ status, configured, authorization }, profile) {
    const blocked = (status.state === 'failed' && ['cleanup', 'unclosed-generation'].includes(status.reason)) ||
        (status.state === 'closed' &&
            (!status.result.closeConfirmed || status.result.cleanupError !== undefined));
    const probe = configured && !blocked;
    const restart = probe && ['failed', 'closed', 'reconnecting'].includes(status.state);
    let label;
    switch (status.state) {
        case 'connected':
            label =
                say('已连接', 'Connected') +
                    ' · ' +
                    status.toolCount +
                    say(' 个工具', status.toolCount === 1 ? ' tool' : ' tools');
            break;
        case 'connecting':
            label = status.attempt === 0 ? say('启动中', 'Starting') : say('重连中', 'Reconnecting');
            break;
        case 'disabled':
            label = say('已停用', 'Disabled');
            break;
        case 'closed':
            label = say('已关闭', 'Closed');
            break;
        case 'failed':
            label = say('失败', 'Failed');
            break;
        case 'reconnecting':
            label = say('等待重连', 'Retry scheduled');
            break;
        case 'waiting-credentials':
            label = say('缺少凭据', 'Missing credentials');
            break;
        case 'waiting-authorization': {
            const why = {
                missing: say('未授权', 'No grant'),
                expired: say('已过期', 'Expired'),
                binding: say('账号绑定已改变', 'Account binding changed'),
                rejected: say('被拒绝', 'Rejected'),
                scope: say('授权范围不足', 'Insufficient scope'),
            }[status.reason];
            label = say('待授权', 'Authorization required') + ' · ' + why;
            break;
        }
    }
    const failedReason = status.state === 'failed' &&
        {
            cleanup: say('清理失败', 'Cleanup failed'),
            load: say('宿主加载失败', 'Host load failed'),
            'reconnect-disabled': say('自动重连已关闭', 'Automatic reconnect disabled'),
            'gave-up': say('自动重连次数已用尽', 'Reconnect attempts exhausted'),
            'unclosed-generation': say('上次连接未确认关闭', 'Previous connection closure unconfirmed'),
        }[status.reason];
    const reason = authorization?.phase === 'failed'
        ? cause(authorization.lastError)
        : 'lastError' in status && status.lastError
            ? cause(status.lastError)
            : status.state === 'connected'
                ? status.toolCount
                    ? say('工具已注册', 'Tools registered')
                    : say('服务已连接，未注册工具', 'Connected with no registered tools')
                : failedReason || label;
    let next = '';
    if (blocked)
        next = say('清理未完成。请重启 DSH 宿主。', 'Cleanup incomplete. Restart the DSH host.');
    else if (status.state === 'waiting-credentials') {
        const ref = status.lastError.length <= diagnosticLimit && status.lastError.match(/credential "([A-Za-z_][A-Za-z0-9_]{0,100})" is not configured/)?.[1];
        next =
            say('补齐该凭据后复测。默认本地提供方使用 $DSH_HOME/.credentials.yaml；自定义提供方见配置档。', 'Restore the credential and test again. The default local provider uses $DSH_HOME/.credentials.yaml. For a custom provider, check the profile.') +
                (ref ? ' ' + ref : '') +
                ' · ' +
                profile;
    }
    else if (status.state === 'waiting-authorization')
        next =
            say('检查此配置档的连接器插件及账号入口，再通过该插件重新授权。', 'Check the connector plugin and its account entry in this profile, then authorize through that plugin.') +
                ' ' +
                profile;
    else if (restart)
        next = say('检查服务进程或网络后复测。活动连接仍未恢复。', 'Check the process or network and test again. The live connection is down.');
    return {
        label,
        reason,
        next,
        probe,
        restart,
        tone: status.state === 'connected' ? 'good' : blocked || status.state === 'failed' ? 'bad' : 'muted',
    };
}
export class McpDiagnostics {
    ctx;
    state;
    lifetime;
    manager;
    slots = new Map();
    revision = 0;
    issue = '';
    profile = '';
    constructor(ctx, state) {
        this.ctx = ctx;
        this.state = state;
    }
    close() {
        this.lifetime?.abort();
        for (const slot of this.slots.values())
            slot.job?.abort();
        this.slots.clear();
        this.lifetime = undefined;
        this.manager = undefined;
    }
    open(selected) {
        this.close();
        this.issue = '';
        const lifetime = (this.lifetime = new AbortController());
        const profile = this.ctx.get('profileContext');
        this.profile = diagnosticText(profile?.patchPath ?? 'cordis.patch.yml');
        this.manager = this.ctx.get('mcpManager');
        pushControlNew(this.state, {
            seq: RESYNC_CONTROL_SEQ,
            kind: 'mcp_open',
            control: true,
            payload: { selected: cleanDisplayText(selected ?? '') },
        });
        if (!this.manager) {
            this.issue =
                say('未加载 MCP 管理器。请检查此配置档中的 @deepseek-ai/dsh-mcp-manager 条目：', 'MCP manager is not loaded. Check the @deepseek-ai/dsh-mcp-manager entry in ') + this.profile;
            this.publish();
            return;
        }
        void this.watch(this.manager, lifetime.signal);
    }
    async watch(manager, signal) {
        try {
            this.refresh(manager.list());
            for await (const servers of manager.watch(signal)) {
                if (signal.aborted)
                    return;
                this.refresh(servers);
            }
            if (!signal.aborted)
                throw new Error('manager stopped');
        }
        catch (error) {
            if (!signal.aborted)
                this.readFailed(error);
        }
    }
    readFailed(error) {
        this.close();
        this.issue = say('状态读取失败', 'Status read failed') + ' · ' + cause(error) + ' · ' + this.profile;
        this.publish();
    }
    // list/watch exposes names, not a configuration generation. Compare a transient
    // digest for configured rows, including disabled entries that have no live instance.
    configId(name) {
        const config = this.manager?.config.servers.get()[name];
        return config && createHash('sha256').update(JSON.stringify(config)).digest('hex');
    }
    refresh(servers) {
        const updated = new Map();
        for (const server of servers) {
            const configId = this.configId(server.name);
            const old = this.slots.get(server.name);
            // A fresh connection attempt, enable/disable or removal retires old actions.
            const replaced = old &&
                (old.configId !== configId ||
                    server.configured !== old.server.configured ||
                    (server.status.state === 'connected' &&
                        old.server.status.state === 'connected' &&
                        server.status.connectedAt !== old.server.status.connectedAt) ||
                    (server.status.state === 'failed' &&
                        old.server.status.state === 'failed' &&
                        server.status.reason !== 'cleanup' &&
                        old.server.status !== server.status) ||
                    (!old.restarting &&
                        (server.status.state === 'disabled' ||
                            server.status.state === 'connecting' ||
                            old.server.status.state === 'disabled') &&
                        server.status.state !== old.server.status.state));
            if (!old || replaced) {
                old?.job?.abort();
                updated.set(server.name, { server, configId, revision: ++this.revision });
            }
            else {
                if (old.server.status !== server.status)
                    old.revision = ++this.revision;
                old.server = server;
                updated.set(server.name, old);
            }
        }
        for (const [name, slot] of this.slots)
            if (!updated.has(name))
                slot.job?.abort();
        this.slots = updated;
        this.publish();
    }
    publish() {
        const rows = [...this.slots.values()].map(({ server, revision, job, receipt, cleanupBlocked, restartError }) => ({
            name: cleanDisplayText(server.name),
            revision,
            ...describe(server, this.profile),
            busy: !!job,
            ...(cleanupBlocked
                ? {
                    probe: false,
                    restart: false,
                    next: say('清理未完成。请重启 DSH 宿主。', 'Cleanup incomplete. Restart the DSH host.'),
                }
                : {}),
            ...(restartError ? { reason: restartError } : {}),
            summary: receipt?.summary ?? '',
            detail: receipt?.detail ?? '',
        }));
        pushControlNew(this.state, {
            seq: RESYNC_CONTROL_SEQ,
            control: true,
            kind: 'mcp_snapshot',
            payload: { rows, issue: this.issue },
        });
    }
    action(action) {
        if (action.scope === 'open')
            return this.open(action.text);
        if (action.scope === 'close')
            return this.close();
        const slot = [...this.slots.values()].find(candidate => candidate.revision === action.revision && cleanDisplayText(candidate.server.name) === action.text);
        const manager = this.manager;
        if (!slot || !manager || slot.job || slot.cleanupBlocked)
            return;
        let live;
        try {
            live = manager.list().find((row) => row.name === slot.server.name);
        }
        catch (error) {
            this.readFailed(error);
            return;
        }
        if (action.scope === 'restart' && live?.status !== slot.server.status)
            return;
        if (!live || this.configId(live.name) !== slot.configId || live.status.state !== slot.server.status.state)
            return;
        const access = describe(live, this.profile);
        if (!access[action.scope])
            return;
        const job = (slot.job = new AbortController());
        slot.restarting = action.scope === 'restart';
        slot.restartError = undefined;
        this.publish();
        void this.run(manager, slot, job, action.scope);
    }
    async run(manager, slot, job, operation) {
        try {
            if (operation === 'restart')
                await manager.restart(slot.server.name);
            else {
                const result = await manager.probe(slot.server.name, { signal: job.signal });
                if (!job.signal.aborted && (result.ok || result.message !== 'probe aborted')) {
                    slot.receipt = presentResult(result);
                    slot.cleanupBlocked = !result.closeConfirmed || result.cleanupError !== undefined;
                }
            }
        }
        catch (error) {
            if (!job.signal.aborted) {
                const summary = (operation === 'probe' ? say('宿主测试', 'Host probe') : say('宿主重连', 'Host restart')) +
                    ' · ' +
                    cause(error);
                if (operation === 'restart')
                    slot.restartError = summary;
                else
                    slot.receipt = { summary, detail: summary };
            }
        }
        finally {
            if (!job.signal.aborted && this.slots.get(slot.server.name) === slot) {
                slot.job = undefined;
                slot.restarting = false;
                this.publish();
            }
        }
    }
}
//# sourceMappingURL=mcp-diagnostics.js.map