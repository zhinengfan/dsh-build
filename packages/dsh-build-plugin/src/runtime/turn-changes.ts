import { realpath } from 'node:fs/promises';
import { canonicalDiff, canPreviewPath, cleanDisplayText, isSensitivePreviewLine } from './change-safety.js';
import { randomUUID } from 'node:crypto';
import { resolve } from 'node:path';
import type { Context } from '@deepseek-ai/cordis';
import type { Session, SessionEvent } from '@deepseek-ai/dsh-session';
import type { WorkspaceChanges, WorkspaceChangedFile } from '@deepseek-ai/dsh-workspace-changes';
import type { TuiAction } from '../types.js';

type ChangeSession = {
  id: Session['id'];
  service: WorkspaceChanges;
  markers: Map<number, { turn: number; token: string }>;
};

// Restored sessions can reuse both the id and sequence of a disposed session.
const live = new WeakMap<object, ChangeSession>();

// Deliverables can exist before any workspace/changes marker.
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
    if (!recorder || recorder.service !== service) {
      if (recorder) cancelChangePreviews(session);
      recorder = { id: session.id, service, markers: new Map() };
      live.set(session, recorder);
    }
    if (!recorder.markers.has(event.seq)) recorder.markers.set(event.seq, { turn: event.data.turn, token: randomUUID() });
  });
  ctx.on('session/disposed', session => {
    cancelChangePreviews(session);
    live.delete(session);
  });
}

export async function sessionChangedFiles(session: object) {
  const dirs = new Map<string, string>();
  const recorder = live.get(session);
  const files = new Map<string, WorkspaceChangedFile>();
  if (recorder) {
    for (const seq of recorder.markers.keys()) {
      const summary = recorder.service.summary(recorder.id, seq);
      if (!summary) continue;
      const dir = dirs.get(summary.cwd) ?? await realpath(summary.cwd).catch(() => summary.cwd);
      dirs.set(summary.cwd, dir);
      for (const file of summary.files) {
        const path = resolve(dir, file.path);
        files.set(path, { ...file, path });
      }
    }
  }
  return [...files.values()];
}

export function turnChanges(session: object | undefined, events: SessionEvent[], turn: number, delivered: { path: string }[]) {
  const recorder = session && live.get(session);
  if (!recorder) return;
  let marker: SessionEvent | undefined;
  for (let i = events.length - 1; i >= 0; i--) {
    const event = events[i];
    if (event?.type === 'tool/result') return;
    if (event?.type === 'workspace/changes') {
      marker = event;
      break;
    }
  }
  if (marker?.type !== 'workspace/changes' || marker.data.turn !== turn) return;
  const seq = marker.seq;
  const token = recorder.markers.get(seq)?.token;
  if (!token) return;
  const summary = recorder.service.summary(recorder.id, seq);
  if (summary?.turn !== turn || !summary.total) return;
  const { total, added, deleted, cwd } = summary;
  const paths = new Set(delivered.map(file => resolve(cwd, file.path)));
  const files = summary.files.map(file => ({
    path: file.path, display: cleanDisplayText(file.display),
    added: file.added, deleted: file.deleted,
    binary: !!file.binary, oversized: !!file.oversized,
    previewable: canPreviewPath(file),
    presented: paths.has(resolve(cwd, file.path)),
  }));
  return { token, seq, turn, snapshot: !!summary.snapshot, total, added, deleted, files };
}

async function deliveryTarget(recorder: ChangeSession, turn: number, path: string) {
  const captures = [...recorder.markers]
    .filter(([, marker]) => marker.turn === turn)
    .sort(([a], [b]) => b - a);
  for (const [seq, marker] of captures) {
    const summary = recorder.service.summary(recorder.id, seq);
    if (summary?.turn !== turn) continue;
    const target = await canonicalDiff(resolve(summary.cwd, path));
    for (const [index, file] of summary.files.entries()) {
      const candidate = await canonicalDiff(resolve(summary.cwd, file.path)).catch(() => undefined);
      if (candidate === target) return { token: marker.token, seq, turn, index };
    }
  }
}

export async function changePreview(
  session: Session,
  action: Extract<TuiAction, { type: 'change-preview' }>,
  publish: (lines: string[]) => void,
  readDelivery?: (path: string, signal: AbortSignal) => Promise<string[]>,
) {
  const { requestId, values } = action;
  let requests = previews.get(session);
  if (!requests) previews.set(session, requests = new Map());
  if (action.scope === 'cancel') {
    requests.get(requestId)?.abort();
    requests.delete(requestId);
    return;
  }
  const controller = new AbortController();
  requests.set(requestId, controller);
  let lines: string[] = [];
  try {
    const recorder = live.get(session);
    if ('path' in values && !canPreviewPath(values)) return;
    const target = 'path' in values && recorder && values.turn != null
      ? await deliveryTarget(recorder, values.turn, values.path) ?? values : values;
    if (controller.signal.aborted) return;
    if ('path' in target) {
      const preview = await readDelivery?.(target.path, controller.signal) ?? [];
      const nextHunk = preview.findIndex((line, index) => index > 0 && line.startsWith('@@ '));
      lines = preview.slice(0, nextHunk < 0 ? 9 : Math.min(nextHunk, 9));
      return;
    }
    const { token, seq, turn, index } = target;
    if (!recorder || recorder.markers.get(seq)?.token !== token) {
      requests.delete(requestId);
      return;
    }
    const { service } = recorder;
    const summary = service.summary(session.id, seq);
    const file = summary?.files[index];
    if (summary?.turn !== turn || !file || !canPreviewPath(file)) return;
    const diff = await service.diff(session.id, seq, index, controller.signal);
    if (diff?.kind === 'text' && !diff.coarse && diff.path === file.path && diff.display === file.display) {
      const hunk = diff.hunks[0];
      if (hunk && !hunk.lines.slice(0, 8).some(isSensitivePreviewLine)) {
        const status = !diff.before ? 'A' : !diff.after ? 'D' : 'M';
        lines = [`${status}  @@ -${hunk.oldStart},${hunk.oldLines} +${hunk.newStart},${hunk.newLines} @@`,
          ...hunk.lines.slice(0, 8).map(line => cleanDisplayText(line.slice(0, 160)).replace(/[\ud800-\udbff]$/u, '�'))];
      }
    }
  } catch {
    // A snapshot can disappear while a comparison is in flight.
  } finally {
    if (requests.get(requestId) === controller) {
      requests.delete(requestId);
      publish(lines);
    }
  }
}
