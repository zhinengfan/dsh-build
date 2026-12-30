import { randomUUID } from 'node:crypto';
import { resolve } from 'node:path';
import type { Context } from '@deepseek-ai/cordis';
import type { Session, SessionEvent } from '@deepseek-ai/dsh-session';
import type { WorkspaceChanges, WorkspaceChangesSummary } from '@deepseek-ai/dsh-workspace-changes';
import type { TuiAction } from '../types.js';
import {
  canonicalDiff, type ChangePreview, cleanDisplayText, isSensitivePreviewLine, previewIssue, unavailable,
} from './change-safety.js';

type Marker = {
  seq: number;
  token: string;
  issued?: { cwd: string; files: { path: string; display: string }[] };
};

type ChangeSession = {
  id: Session['id'];
  service: WorkspaceChanges;
  byTurn: Map<number, Marker>;
};

// Restored sessions can reuse both the id and sequence of a disposed session.
const live = new WeakMap<object, ChangeSession>();
const previews = new WeakMap<object, Map<string, AbortController>>();

export function cancelChangePreviews(session: Session) {
  const requests = previews.get(session);
  if (!requests) return;
  for (const request of requests.values()) request.abort();
  requests.clear();
}

export function installTurnChanges(ctx: Context) {
  ctx.on('session/event', (session, event) => {
    if (event.type !== 'workspace/changes') return;
    const service = ctx.get('workspaceChanges');
    if (!service) return;
    let recorder = live.get(session);
    if (!recorder || recorder.service !== service || recorder.id !== session.id) {
      if (recorder) cancelChangePreviews(session);
      recorder = { id: session.id, service, byTurn: new Map() };
      live.set(session, recorder);
    }
    const { turn } = event.data;
    const previous = recorder.byTurn.get(turn);
    if (!previous || event.seq > previous.seq) recorder.byTurn.set(turn, { seq: event.seq, token: randomUUID() });
  });
  ctx.on('session/disposed', session => {
    cancelChangePreviews(session);
    live.delete(session);
  });
}

function missingCapture(seq: number, turn: number, unavailable: 'released' | 'incomplete') {
  return { seq, turn, unavailable };
}

export function turnChanges(session: object | undefined, events: SessionEvent[], turn: number, delivered: { path: string }[]) {
  // A marker made before the final tool result is superseded by the host's end-of-turn capture.
  for (let i = events.length - 1; i >= 0; i--) {
    const event = events[i];
    if (event?.type === 'tool/result') return;
    if (event?.type !== 'workspace/changes' || event.data.turn !== turn) continue;
    const { seq } = event;
    const recorder = session && live.get(session);
    const marker = recorder?.byTurn.get(turn);
    if (!recorder || !marker || marker.seq !== seq) return missingCapture(seq, turn, 'released');
    try {
      const summary = recorder.service.summary(recorder.id, seq);
      if (!summary) return missingCapture(seq, turn, 'released');
      if (summary.turn !== turn || summary.total < summary.files.length) return missingCapture(seq, turn, 'incomplete');
      const { total, added, deleted, cwd } = summary;
      if (!total) return;
      const paths = new Set(delivered.map(file => resolve(cwd, file.path)));
      const files = summary.files.map(file => {
        const path = resolve(cwd, file.path);
        const issue = previewIssue({ ...file, path });
        return {
          path, display: cleanDisplayText(file.display), added: file.added, deleted: file.deleted,
          binary: !!file.binary, oversized: !!file.oversized, previewable: !issue,
          ...(issue && { unavailable: issue }), presented: paths.has(path),
        };
      });
      // Remember only the identities shown to this client, never the contents.
      marker.issued ??= { cwd, files: summary.files.map(({ path, display }) => ({ path, display })) };
      return { token: marker.token, seq, turn, snapshot: !!summary.snapshot, total, added, deleted, files };
    } catch {
      return missingCapture(seq, turn, 'incomplete');
    }
  }
}

async function deliveryIndex(summary: WorkspaceChangesSummary, path: string, signal: AbortSignal) {
  const resolved = resolve(summary.cwd, path);
  const exact = summary.files.findIndex(file => resolve(summary.cwd, file.path) === resolved);
  if (exact >= 0) return exact;
  const target = await canonicalDiff(resolved);
  for (const [index, file] of summary.files.entries()) {
    signal.throwIfAborted();
    const candidate = await canonicalDiff(resolve(summary.cwd, file.path)).catch(() => undefined);
    if (candidate === target) return index;
  }
  return -1;
}

type PreviewAction = Extract<TuiAction, { type: 'change-preview' }>;

async function readCapture(session: Session, values: PreviewAction['values'], signal: AbortSignal): Promise<ChangePreview | undefined> {
  const recorder = live.get(session);
  const { turn } = values;
  if (turn == null || !recorder || recorder.id !== session.id) return unavailable('released');
  const marker = recorder.byTurn.get(turn);
  if (!marker) return unavailable('released');
  const { seq } = marker;
  if ('token' in values) {
    // A newly captured comparison can supersede an already displayed row.
    // Complete the old request without looking up the replacement's contents.
    if (values.seq !== seq) return unavailable('released');
    if (values.token !== marker.token || !marker.issued) return;
  }
  if ('path' in values && previewIssue(values)) return unavailable('restricted');
  const { service } = recorder;
  const summary = service.summary(session.id, seq);
  if (!summary) return unavailable('released');
  if (summary.turn !== turn) return unavailable('incomplete');
  const { cwd } = summary;
  const index = 'path' in values ? await deliveryIndex(summary, values.path, signal) : values.index;
  const file = summary.files[index];
  if (!Number.isSafeInteger(index) || !file) return unavailable('incomplete');
  const { path, display } = file;
  const issue = previewIssue({ ...file, path: resolve(cwd, path) });
  if (issue) return unavailable(issue);
  const issued = marker.issued;
  if (issued && (issued.cwd !== cwd || issued.files[index]?.path !== path || issued.files[index]?.display !== display)) {
    return unavailable('incomplete');
  }
  signal.throwIfAborted();
  if (recorder.byTurn.get(turn) !== marker) return unavailable('released');
  const diff = await service.diff(session.id, seq, index, signal);
  signal.throwIfAborted();
  const current = service.summary(session.id, seq);
  if (!diff || !current || live.get(session) !== recorder || recorder.byTurn.get(turn) !== marker) return unavailable('released');
  if (current.turn !== turn || current.cwd !== cwd || current.files[index]?.path !== path
    || current.files[index]?.display !== display || diff.path !== path || diff.display !== display) return unavailable('incomplete');
  if (diff.kind !== 'text') return unavailable(diff.kind);
  if (diff.coarse) return unavailable('incomplete');
  const hunk = diff.hunks[0];
  if (!hunk?.lines.length) return unavailable('no-text');
  if (diff.hunks.some(part => part.lines.some(isSensitivePreviewLine))) return unavailable('restricted');
  const status = !diff.before ? 'A' : !diff.after ? 'D' : 'M';
  return { lines: [`${status}  @@ -${hunk.oldStart},${hunk.oldLines} +${hunk.newStart},${hunk.newLines} @@`,
    ...hunk.lines.slice(0, 8).map(line => cleanDisplayText(line.slice(0, 160)).replace(/[\ud800-\udbff]$/u, '�'))] };
}

export async function changePreview(session: Session, action: PreviewAction, publish: (preview: ChangePreview) => void) {
  const { requestId, values } = action;
  let requests = previews.get(session);
  if (!requests) previews.set(session, requests = new Map());
  requests.get(requestId)?.abort();
  if (action.scope === 'cancel') {
    requests.delete(requestId);
    return;
  }
  const controller = new AbortController();
  requests.set(requestId, controller);
  const preview = await readCapture(session, values, controller.signal).catch(() => unavailable('incomplete'));
  if (requests.get(requestId) === controller) {
    requests.delete(requestId);
    if (preview) publish(preview);
  }
}
