import { randomUUID } from 'node:crypto';
import type { Context, Logger } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { createUserMessage } from '@deepseek-ai/dsh-llm';
import type { SandboxExecutionPolicy } from '@deepseek-ai/dsh-sandbox';
import type { ShellExecSpec, ShellExecutor, ShellRunResult } from '@deepseek-ai/dsh-shell';
import type { ShellEnvRegistry } from '@deepseek-ai/dsh-shell-env';
import type {} from '@deepseek-ai/dsh-working-directory';
import { diagnosticText } from './model-diagnostics.js';
import { t } from '../i18n.js';
import { pushControlNew } from './window-control.js';
import type { ReceiptSink } from './submission-receipt.js';
import { currentLiveEntryOf, type RuntimeState } from './state.js';
import {
  RESYNC_CONTROL_SEQ,
  SHELL_EVENT_VERSION,
  type PresentationEvent,
  type ShellLifecycleEvent,
  type ShellState,
  type TuiAction,
} from '../types.js';

type Submit = Extract<TuiAction, { type: 'shell-execute' }>;

export interface ActiveInlineShell {
  sessionId: string;
  receipt: ReceiptSink;
  controller: AbortController;
  running: ShellLifecycleEvent;
  done: Promise<void>;
}

function shellEvent(sessionId: string, record: ShellLifecycleEvent): PresentationEvent {
  return {
    seq: RESYNC_CONTROL_SEQ,
    kind: 'dsh-build/shell',
    payload: { ...record },
    control: true,
    sessionId,
  };
}

export function repushInlineShells(state: RuntimeState, sessionId: string): void {
  for (const run of state.inlineShells?.values() ?? []) {
    if (run.sessionId === sessionId) run.receipt(shellEvent(sessionId, run.running), 'progress');
  }
}

export function abortInlineShellForSession(state: RuntimeState, sessionId: string): void {
  for (const run of state.inlineShells?.values() ?? []) {
    if (run.sessionId === sessionId) run.controller.abort();
  }
}

/** Close admission in the caller before draining, while the sessions can still accept results. */
export async function stopInlineShells(state: RuntimeState, sessionId?: string): Promise<void> {
  const runs = [...(state.inlineShells?.values() ?? [])]
    .filter((run) => sessionId === undefined || run.sessionId === sessionId);
  for (const run of runs) run.controller.abort();
  const outcomes = await Promise.allSettled(runs.map((run) => run.done));
  const failures = outcomes.flatMap((outcome) => outcome.status === 'rejected' ? [errorText(outcome.reason)] : []);
  if (failures.length > 0) throw new Error(failures.join('; '));
}

function reject(receipt: ReceiptSink, sessionId: string, submissionId: string, reason: string): void {
  receipt({
    seq: RESYNC_CONTROL_SEQ,
    kind: 'shell-submit-rejected',
    payload: { submissionId, reason },
    control: true,
    sessionId,
  });
}

function errorText(error: unknown): string {
  return diagnosticText(error instanceof Error ? error.message : String(error));
}

async function prepare(
  ctx: Context,
  shell: ShellExecutor,
  agent: Agent,
  command: string,
  signal: AbortSignal,
): Promise<ShellExecSpec> {
  signal.throwIfAborted();
  const workingDirectory = ctx.get('workingDirectory');
  const policyService: { resolve(input: { session: Agent['session'] }): SandboxExecutionPolicy } | undefined =
    ctx.get('sandboxPolicy');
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
  const collect = shellEnv.collect as (
    input: Pick<Parameters<ShellEnvRegistry['collect']>[0], 'agent' | 'signal'>,
  ) => ReturnType<ShellEnvRegistry['collect']>;
  const dshEnv = collect.call(shellEnv, { agent, signal });
  return shell.resolve({ command, workdir, signal, sandboxPolicy, dshEnv });
}

function formatCarrierText(record: ShellLifecycleEvent): string {
  const lines = [
    'Manual Shell result',
    `command: ${record.command}`,
    ...(record.cwd === '' ? [] : [`cwd: ${record.cwd}`]),
    `state: ${record.state}`,
  ];
  if (record.exitCode !== undefined) lines.push(`exit code: ${String(record.exitCode)}`);
  if (record.signal !== undefined && record.signal !== null) lines.push(`signal: ${record.signal}`);
  if (record.timedOut === true) lines.push('timed out: true');
  if (record.aborted === true) lines.push('aborted: true');
  if (record.sandbox !== undefined) {
    lines.push(`sandbox: ${record.sandbox.mode}${record.sandbox.denied ? ' (denied)' : ''}`);
  }
  if (record.stdout !== undefined && record.stdout.length > 0) lines.push(`stdout:\n${record.stdout}`);
  if (record.stderr !== undefined && record.stderr.length > 0) lines.push(`stderr:\n${record.stderr}`);
  if (record.errorMessage !== undefined && record.errorMessage.length > 0) {
    lines.push(`error: ${record.errorMessage}`);
  }
  return lines.join('\n');
}

function settledStateOf(result: ShellRunResult): ShellState {
  if (result.aborted) return 'cancelled';
  if (result.sandbox?.denied) return 'denied';
  if (result.timedOut || result.signal !== null || result.exitCode !== 0) return 'error';
  return 'success';
}

export async function runInlineShell(
  ctx: Context,
  state: RuntimeState,
  logger: Logger,
  agent: Agent,
  action: Submit,
  receipt: ReceiptSink = event => pushControlNew(state, event),
): Promise<void> {
  const sessionId = String(agent.id);
  if (state.disposed || state.inputStopped || action.sessionId !== sessionId) {
    reject(receipt, action.sessionId ?? sessionId, action.submissionId, t('terminal.session_changed'));
    return;
  }

  let shell: ShellExecutor | undefined;
  try {
    shell = ctx.get('shell');
  } catch (error) {
    logger.warn(`[dsh-build-tui] inline shell service lookup failed: ${errorText(error)}`);
  }
  if (shell == null) {
    reject(receipt, sessionId, action.submissionId, t('shell.unavailable'));
    return;
  }

  const executionId = `shell-${randomUUID()}`;
  const controller = new AbortController();
  const running: ShellLifecycleEvent = {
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
  const run: ActiveInlineShell = { sessionId, controller, running, done, receipt };
  runs.set(executionId, run);
  try {
    await done;
  } catch (error) {
    logger.warn(`[dsh-build-tui] inline shell lifecycle failed: ${errorText(error)}`);
  }
}

async function execute(
  ctx: Context,
  state: RuntimeState,
  logger: Logger,
  agent: Agent,
  shell: ShellExecutor,
  run: ActiveInlineShell,
  canStart: () => boolean,
): Promise<void> {
  const { sessionId, controller: { signal } } = run;
  const { submissionId, command } = run.running;
  run.receipt(shellEvent(sessionId, run.running), 'progress');
  let spec: ShellExecSpec;
  try {
    if (state.disposed) run.controller.abort();
    spec = await prepare(ctx, shell, agent, command, signal);
    if (state.disposed) run.controller.abort();
    signal.throwIfAborted();
    if (!canStart()) throw new Error(t('terminal.session_changed'));
  } catch (error) {
    const cancelled = signal.aborted;
    const reason = errorText(error);
    const record: ShellLifecycleEvent = cancelled
      ? { ...run.running, state: 'cancelled', seq: 1, aborted: true }
      : { ...run.running, state: 'dropped', seq: 1, errorMessage: reason };
    if (cancelled) {
      publishResult(run.receipt, logger, agent, sessionId, record);
    } else {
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
  let record: ShellLifecycleEvent;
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
  } catch (error) {
    record = signal.aborted
      ? { ...settled, state: 'cancelled', aborted: true }
      : { ...settled, state: 'error', errorMessage: errorText(error) };
  }

  publishResult(run.receipt, logger, agent, sessionId, record);
  if (record.state === 'denied') {
    reject(run.receipt, sessionId, submissionId, t('shell.denied'));
  }
}

function publishResult(
  receipt: ReceiptSink,
  logger: Logger,
  agent: Agent,
  sessionId: string,
  record: ShellLifecycleEvent,
): void {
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
  } catch (error) {
    logger.warn(`[dsh-build-tui] inline shell carrier inject failed: ${errorText(error)}`);
    const failure = t('shell.result_unsaved');
    visible = { ...record, errorMessage: record.errorMessage ? `${record.errorMessage}\n${failure}` : failure };
  }
  receipt(shellEvent(sessionId, visible), record.state === 'denied' ? 'progress' : undefined);
}
