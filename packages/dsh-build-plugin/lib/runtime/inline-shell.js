import { randomUUID } from 'node:crypto';
import { createUserMessage } from '@deepseek-ai/dsh-llm';
import { diagnosticText } from './model-diagnostics.js';
import { t } from '../i18n.js';
import { pushControlNew } from './window-control.js';
import { currentLiveEntryOf } from './state.js';
import { RESYNC_CONTROL_SEQ, SHELL_EVENT_VERSION, } from '../types.js';
function shellEvent(sessionId, record) {
    return {
        seq: RESYNC_CONTROL_SEQ,
        kind: 'dsh-build/shell',
        payload: { ...record },
        control: true,
        sessionId,
    };
}
export function repushInlineShells(state, sessionId) {
    for (const run of state.inlineShells?.values() ?? []) {
        if (run.sessionId === sessionId)
            run.receipt(shellEvent(sessionId, run.running), 'progress');
    }
}
export function abortInlineShellForSession(state, sessionId) {
    for (const run of state.inlineShells?.values() ?? []) {
        if (run.sessionId === sessionId)
            run.controller.abort();
    }
}
/** Close admission in the caller before draining, while the sessions can still accept results. */
export async function stopInlineShells(state, sessionId) {
    const runs = [...(state.inlineShells?.values() ?? [])]
        .filter((run) => sessionId === undefined || run.sessionId === sessionId);
    for (const run of runs)
        run.controller.abort();
    const outcomes = await Promise.allSettled(runs.map((run) => run.done));
    const failures = outcomes.flatMap((outcome) => outcome.status === 'rejected' ? [errorText(outcome.reason)] : []);
    if (failures.length > 0)
        throw new Error(failures.join('; '));
}
function reject(receipt, sessionId, submissionId, reason) {
    receipt({
        seq: RESYNC_CONTROL_SEQ,
        kind: 'shell-submit-rejected',
        payload: { submissionId, reason },
        control: true,
        sessionId,
    });
}
function errorText(error) {
    return diagnosticText(error instanceof Error ? error.message : String(error));
}
async function prepare(ctx, shell, agent, command, signal) {
    signal.throwIfAborted();
    const workingDirectory = ctx.get('workingDirectory');
    const policyService = ctx.get('sandboxPolicy');
    const shellEnv = ctx.get('shellEnv');
    if (workingDirectory == null || policyService == null || shellEnv == null) {
        throw new Error(t('shell.unavailable'));
    }
    const workdir = await workingDirectory.ensure(agent, signal);
    signal.throwIfAborted();
    const sandboxPolicy = policyService.resolve({ session: agent.session });
    if (sandboxPolicy.mode !== 'danger-full-access' && shell.sandboxMode === undefined) {
        throw new Error(t('shell.unavailable'));
    }
    // The registry shares its input with model tools. A manual command has
    // session and cancellation context, but no model tool call or token.
    const collect = shellEnv.collect;
    const dshEnv = collect.call(shellEnv, { agent, signal });
    return shell.resolve({ command, workdir, signal, sandboxPolicy, dshEnv });
}
function formatCarrierText(record) {
    const lines = [
        'Manual Shell result',
        `command: ${record.command}`,
        ...(record.cwd === '' ? [] : [`cwd: ${record.cwd}`]),
        `state: ${record.state}`,
    ];
    if (record.exitCode !== undefined)
        lines.push(`exit code: ${String(record.exitCode)}`);
    if (record.signal !== undefined && record.signal !== null)
        lines.push(`signal: ${record.signal}`);
    if (record.timedOut === true)
        lines.push('timed out: true');
    if (record.aborted === true)
        lines.push('aborted: true');
    if (record.sandbox !== undefined) {
        lines.push(`sandbox: ${record.sandbox.mode}${record.sandbox.denied ? ' (denied)' : ''}`);
    }
    if (record.stdout !== undefined && record.stdout.length > 0)
        lines.push(`stdout:\n${record.stdout}`);
    if (record.stderr !== undefined && record.stderr.length > 0)
        lines.push(`stderr:\n${record.stderr}`);
    if (record.errorMessage !== undefined && record.errorMessage.length > 0) {
        lines.push(`error: ${record.errorMessage}`);
    }
    return lines.join('\n');
}
function settledStateOf(result) {
    if (result.aborted)
        return 'cancelled';
    if (result.sandbox?.denied)
        return 'denied';
    if (result.timedOut || result.signal !== null || result.exitCode !== 0)
        return 'error';
    return 'success';
}
export async function runInlineShell(ctx, state, logger, agent, action, receipt = event => pushControlNew(state, event)) {
    const sessionId = String(agent.id);
    if (state.disposed || state.inputStopped || action.sessionId !== sessionId) {
        reject(receipt, action.sessionId ?? sessionId, action.submissionId, t('terminal.session_changed'));
        return;
    }
    let shell;
    try {
        shell = ctx.get('shell');
    }
    catch (error) {
        logger.warn(`[dsh-build-tui] inline shell service lookup failed: ${errorText(error)}`);
    }
    if (shell == null) {
        reject(receipt, sessionId, action.submissionId, t('shell.unavailable'));
        return;
    }
    const executionId = `shell-${randomUUID()}`;
    const controller = new AbortController();
    const running = {
        version: SHELL_EVENT_VERSION,
        executionId,
        submissionId: action.submissionId,
        command: action.command,
        cwd: '',
        state: 'running',
        seq: 0,
    };
    const runs = state.inlineShells ??= new Map();
    const executor = shell;
    const owner = currentLiveEntryOf(state);
    const canStart = () => !state.disposed && !state.inputStopped && currentLiveEntryOf(state) === owner;
    const done = Promise.resolve().then(() => execute(ctx, state, logger, agent, executor, run, canStart))
        .finally(() => runs.delete(executionId));
    const run = { sessionId, controller, running, done, receipt };
    runs.set(executionId, run);
    try {
        await done;
    }
    catch (error) {
        logger.warn(`[dsh-build-tui] inline shell lifecycle failed: ${errorText(error)}`);
    }
}
async function execute(ctx, state, logger, agent, shell, run, canStart) {
    const { sessionId, controller: { signal } } = run;
    const { submissionId, command } = run.running;
    run.receipt(shellEvent(sessionId, run.running), 'progress');
    let spec;
    try {
        if (state.disposed)
            run.controller.abort();
        spec = await prepare(ctx, shell, agent, command, signal);
        if (state.disposed)
            run.controller.abort();
        signal.throwIfAborted();
        if (!canStart())
            throw new Error(t('terminal.session_changed'));
    }
    catch (error) {
        const cancelled = signal.aborted;
        const reason = errorText(error);
        const record = cancelled
            ? { ...run.running, state: 'cancelled', seq: 1, aborted: true }
            : { ...run.running, state: 'dropped', seq: 1, errorMessage: reason };
        if (cancelled) {
            publishResult(run.receipt, logger, agent, sessionId, record);
        }
        else {
            run.receipt(shellEvent(sessionId, record), 'progress');
            reject(run.receipt, sessionId, submissionId, reason);
        }
        return;
    }
    run.running = { ...run.running, cwd: spec.workdir };
    run.receipt({
        seq: RESYNC_CONTROL_SEQ,
        kind: 'shell-submit-accepted',
        payload: { submissionId, sessionId },
        control: true,
        sessionId,
    }, 'progress');
    run.receipt(shellEvent(sessionId, run.running), 'progress');
    const settled = { ...run.running, seq: 1 };
    let record;
    try {
        signal.throwIfAborted();
        const execution = await shell.execute(spec);
        const result = await execution.result();
        record = {
            ...settled,
            state: settledStateOf(result),
            exitCode: result.exitCode,
            signal: result.signal,
            timedOut: result.timedOut,
            aborted: result.aborted,
            stdout: result.stdout.text,
            stdoutTruncated: result.stdout.truncated,
            stderr: result.stderr.text,
            stderrTruncated: result.stderr.truncated,
            ...(result.sandbox === undefined
                ? {}
                : {
                    sandbox: {
                        mode: result.sandbox.mode,
                        denied: result.sandbox.denied,
                        ...(result.sandbox.enforcement === undefined ? {} : { enforcement: result.sandbox.enforcement }),
                    },
                }),
        };
    }
    catch (error) {
        record = signal.aborted
            ? { ...settled, state: 'cancelled', aborted: true }
            : { ...settled, state: 'error', errorMessage: errorText(error) };
    }
    publishResult(run.receipt, logger, agent, sessionId, record);
    if (record.state === 'denied') {
        reject(run.receipt, sessionId, submissionId, t('shell.denied'));
    }
}
function publishResult(receipt, logger, agent, sessionId, record) {
    let visible = record;
    try {
        const baseNotice = createUserMessage({
            content: [{ type: 'text', text: formatCarrierText(record) }],
            source: { kind: 'dsh-build' },
        });
        const notice = Object.freeze({
            ...baseNotice,
            meta: { 'dsh-build/shell': { ...record } },
        });
        agent.inject(notice);
    }
    catch (error) {
        logger.warn(`[dsh-build-tui] inline shell carrier inject failed: ${errorText(error)}`);
        const failure = t('shell.result_unsaved');
        visible = { ...record, errorMessage: record.errorMessage ? `${record.errorMessage}\n${failure}` : failure };
    }
    receipt(shellEvent(sessionId, visible), record.state === 'denied' ? 'progress' : undefined);
}
//# sourceMappingURL=inline-shell.js.map