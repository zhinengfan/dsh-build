import type { Context, Logger } from '@deepseek-ai/cordis';
import { SessionId } from '@deepseek-ai/dsh-session';
import { t } from '../i18n.js';
import { RESYNC_CONTROL_SEQ, type TuiAction } from '../types.js';
import { diagnosticText } from './model-diagnostics.js';
import { inspectLeave } from './leave.js';
import { buildResumePickerRefreshEvent, liveResumeSnapshot, removeResumeSessions } from './resume-picker-runtime.js';
import type { RuntimeState } from './state.js';
import { pushControlNew } from './window-control.js';

type Action = Extract<TuiAction, { type: 'resume-delete' }>;
type Outcome =
  | { status: 'success'; ids: readonly string[] }
  | { status: 'partial' | 'timeout'; ids: readonly string[]; reason: string }
  | { status: 'failed' | 'unsupported' | 'unknown'; reason: string };
type Phase = { status: 'ready'; key: string; warning: string } | { status: 'waiting' } | Outcome;
type Deletion = {
  window: RuntimeState['deliveredWindow'];
  sessionId: string;
  requestId: string;
  snapshotId: number;
  revision: number;
  phase: Phase;
  notified: Set<string>;
  reading?: boolean;
  checked?: ReadonlyMap<string, boolean>;
};

// The displayed session may itself be released. The result still belongs to
// this window and request, even after release replaced the list snapshot.
const requests = new WeakMap<RuntimeState, Deletion>();

function validIds(value: unknown): value is string[] {
  return Array.isArray(value) && value.length > 0 && value.every(id => typeof id === 'string' && id.trim().length > 0)
    && new Set(value).size === value.length;
}

function reason(error: unknown): string {
  return diagnosticText(error instanceof Error ? error.message : String(error ?? ''));
}

function failed(error: unknown): Outcome {
  const name = error instanceof Error ? error.name : '';
  const raw = error instanceof Error ? error.message : String(error ?? '');
  const message = diagnosticText(raw);
  const remaining = error && typeof error === 'object' && 'remainingSessionIds' in error && validIds(error.remainingSessionIds)
    ? error.remainingSessionIds : undefined;
  if (name === 'WorkspaceSessionReleaseTimeoutError') {
    // RC2 names the release set sessionIds. A wrapped failure may also report remainingSessionIds.
    const releasing = error instanceof Error && 'sessionIds' in error && validIds(error.sessionIds) ? error.sessionIds : [];
    return { status: 'timeout', ids: [...new Set([...releasing, ...remaining ?? []])], reason: message };
  }
  if (name === 'WorkspaceSessionDeleteUnsupportedError') return { status: 'unsupported', reason: message };
  if (name === 'WorkspaceSessionDeleteOriginError') return { status: 'failed', reason: t('delete.origin') };
  if (remaining) {
    // The registry can report the entire set, including histories already
    // removed. Its wrapper's "still exist" text is not a per-ID verdict.
    return { status: 'partial', ids: remaining, reason: error && typeof error === 'object' && 'cause' in error ? reason(error.cause) : '' };
  }
  const code = error && typeof error === 'object' && 'code' in error ? String(error.code) : '';
  if (!message || /^(AbortError|TimeoutError|DisconnectError|NetworkError)$/.test(name)
    || /^(ECONNRESET|ECONNABORTED|EPIPE|ENOTCONN|ETIMEDOUT|ERR_IPC_CHANNEL_CLOSED)$/.test(code)
    || /disconnect|connection (?:lost|closed|reset)|broken pipe|断联|断开/i.test(raw)) {
    return { status: 'unknown', reason: message };
  }
  return { status: 'failed', reason: message };
}

function checkIds(job: Deletion): Set<string> {
  return new Set([job.sessionId, ...(job.phase.status === 'partial' || job.phase.status === 'timeout' ? job.phase.ids : [])]);
}

function publish(state: RuntimeState, job: Deletion): void {
  if (requests.get(state) !== job || state.deliveredWindow !== job.window || state.disposed) return;
  const { sessionId, requestId, phase, checked, notified } = job;
  const { status } = phase;
  let message: string;
  if (status === 'ready') message = phase.warning;
  else if (status === 'success') message = t('delete.success', { count: phase.ids.length });
  else {
    const text = status === 'waiting' ? '' : phase.reason;
    message = [t('delete.' + status), text].filter(Boolean).join('\n');
    if (status === 'partial' || status === 'timeout' || checked || notified.has(sessionId)) {
      for (const id of checkIds(job)) {
        const present = checked?.get(id);
        const key = notified.has(id) ? 'deleted' : present === undefined ? 'unchecked' : present ? 'present' : 'absent';
        message += '\n' + t('delete.check.' + key, { id: diagnosticText(id) });
      }
    }
    if (job.reading) message += '\n' + t('delete.reading');
  }
  pushControlNew(state, {
    seq: RESYNC_CONTROL_SEQ, kind: 'resume_delete', control: true,
    payload: { requestId, sessionId, status, message },
  });
}

export function noteSessionDeletion(state: RuntimeState, ids: readonly string[]): void {
  removeResumeSessions(state, ids);
  const job = requests.get(state);
  if (!job || job.window !== state.deliveredWindow || job.phase.status === 'success') return;
  const relevant = checkIds(job);
  for (const id of ids) if (job.phase.status === 'waiting' || relevant.has(id)) job.notified.add(id);
  if (!ids.some(id => relevant.has(id))) return;
  if (job.phase.status === 'ready') {
    job.phase = { status: 'failed', reason: t('resume.stale_refused') };
  }
  publish(state, job);
}

async function refresh(ctx: Context, state: RuntimeState, logger: Logger, job: Deletion): Promise<void> {
  if (job.reading) return;
  // A refresh from the receipt page can overtake a lost confirmation.
  // Retire that permission before reading so a late callback cannot delete.
  if (job.phase.status === 'ready') job.phase = { status: 'unknown', reason: '' };
  job.reading = true;
  const before = job.phase;
  const checked = new Map<string, boolean>();
  publish(state, job);
  try {
    const event = await buildResumePickerRefreshEvent(ctx, state);
    if (event && job.window === state.deliveredWindow) {
      const inventory = liveResumeSnapshot(state)?.inventory;
      if (inventory) for (const id of checkIds(job)) checked.set(id, inventory.has(id));
      pushControlNew(state, event);
    }
  } catch (error) {
    logger.warn(`[dsh-build-tui] deletion check failed: ${reason(error)}`);
  } finally {
    if (job.phase === before) job.checked = checked;
    job.reading = false;
    publish(state, job);
  }
}

function preview(ctx: Context, state: RuntimeState, action: Action, job: Deletion): Phase {
  const life = liveResumeSnapshot(state);
  if (!life || life.snapshotId !== job.snapshotId || life.revision !== job.revision
    || !life.lastRows.some(row => row.sessionId === job.sessionId) || state.inputStopped || state.releasedWindow) {
    return { status: 'failed', reason: t('resume.stale_refused') };
  }
  try {
    const supported = ctx.get('sessionPersistence')?.capabilities?.().delete;
    if (supported === false) return { status: 'unsupported', reason: '' };
    if (supported !== true || typeof ctx.get('workspaceRegistry')?.deleteSession !== 'function') {
      return { status: 'failed', reason: t('delete.unavailable') };
    }
    const check = inspectLeave(ctx, state, 'delete', job.sessionId, action.values);
    if (check.kind === 'block') return { status: 'failed', reason: check.hint };
    return check.kind === 'confirm'
      ? { status: 'ready', key: check.key, warning: t('delete.warning', { items: check.items }) }
      : { status: 'ready', key: '', warning: '' };
  } catch (error) {
    return { status: 'failed', reason: reason(error) };
  }
}

export async function runSessionDelete(ctx: Context, state: RuntimeState, logger: Logger, action: Action): Promise<void> {
  const { sessionId, requestId } = action;
  if (state.disposed || state.sideParent || action.sideWindow || typeof requestId !== 'string' || !requestId
    || typeof sessionId !== 'string' || !sessionId.trim()) return;
  const job = requests.get(state);
  if (action.scope === 'prepare') {
    if (job?.requestId === requestId) return;
    const next: Deletion = {
      window: state.deliveredWindow, sessionId, requestId, snapshotId: action.snapshotId, revision: action.revision,
      notified: new Set(), phase: { status: 'waiting' },
    };
    next.phase = preview(ctx, state, action, next);
    requests.set(state, next);
    return publish(state, next);
  }
  if (!job || job.requestId !== requestId || job.sessionId !== sessionId || job.window !== state.deliveredWindow) return;
  if (action.scope === 'refresh') return refresh(ctx, state, logger, job);
  if (job.phase.status !== 'ready') return;
  if (action.scope === 'cancel') {
    requests.delete(state);
    return;
  }
  if (action.scope !== 'confirm') return;
  const check = preview(ctx, state, action, job);
  if (check.status !== 'ready' || check.key !== job.phase.key) {
    job.phase = check.status === 'ready' ? { status: 'failed', reason: t('delete.changed') } : check;
    return publish(state, job);
  }
  // Consume this confirmation before the first await or host callback.
  job.phase = { status: 'waiting' };
  let outcome: Outcome;
  try {
    const ids = await ctx.get('workspaceRegistry')!.deleteSession(SessionId(job.sessionId));
    outcome = validIds(ids) && ids[0] === job.sessionId
      ? { status: 'success', ids } : { status: 'unknown', reason: '' };
  } catch (error) {
    outcome = failed(error);
  }
  job.phase = outcome;
  job.checked = undefined;
  if (outcome.status === 'success') {
    job.notified.clear();
    removeResumeSessions(state, outcome.ids);
  } else {
    const relevant = checkIds(job);
    for (const id of job.notified) if (!relevant.has(id)) job.notified.delete(id);
  }
  publish(state, job);
}
