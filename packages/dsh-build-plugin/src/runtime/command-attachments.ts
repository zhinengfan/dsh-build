import { AsyncLocalStorage } from 'node:async_hooks';
import { randomUUID } from 'node:crypto';
import { constants } from 'node:fs';
import { open, realpath, stat } from 'node:fs/promises';
import { basename, isAbsolute, relative, resolve, sep } from 'node:path';
import type { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { AttachmentStore, FileAttachmentRef } from '@deepseek-ai/dsh-attachment';
import type { CommandFileReceiptResolver } from '@deepseek-ai/dsh-commands';
import type { CommandSubmitAttachment } from '@deepseek-ai/dsh-commands/types';
import type { Session } from '@deepseek-ai/dsh-session';
import { uiLocale } from '../i18n.js';
import type { ExitDrafts, ModelDrafts } from '../types.js';
import type { SubmitImagePayload } from '../attachments.js';
import type { WorkingDirectoryLike } from '../skills.js';
import type { LiveSessionEntry } from './state.js';

export interface FileReferenceServiceLike {
  list(agent: Agent, query: string, signal: AbortSignal): Promise<readonly {
    path: string;
    kind: 'file' | 'directory';
  }[]>;
}

export interface SelectedFile {
  path: string;
  order: number;
}

interface Receipt {
  session: Session;
  submissionId: string;
  attachment: FileAttachmentRef;
  live: () => boolean;
}

const executingSubmission = new AsyncLocalStorage<{
  session: Session;
  submissionId?: string;
  drafts?: ExitDrafts & ModelDrafts;
}>();

export function currentCommand(session: Session) {
  const execution = executingSubmission.getStore();
  return execution?.session === session ? execution : undefined;
}

export function commandExitDrafts(session: Session): (ExitDrafts & ModelDrafts) | undefined {
  return currentCommand(session)?.drafts;
}

export function withCommandSubmission<T>(
  session: Session,
  submissionId: string | undefined,
  execute: () => Promise<T>,
  drafts?: ExitDrafts & ModelDrafts,
): Promise<T> {
  return executingSubmission.run({ session, submissionId, drafts }, execute);
}

export class CommandFileReceipts {
  private readonly receipts = new Map<string, Receipt>();
  readonly resolve: CommandFileReceiptResolver = (agent, id) => {
    const receipt = this.receipts.get(id);
    const execution = executingSubmission.getStore();
    return receipt?.session === agent.session
      && execution?.session === receipt.session
      && execution.submissionId === receipt.submissionId
      && receipt.live()
      ? receipt.attachment : undefined;
  };

  begin(session: Session, submissionId: string, live: () => boolean) {
    const ids: string[] = [];
    let open = true;
    return {
      stage: (attachment: FileAttachmentRef): CommandSubmitAttachment => {
        if (!open || !live()) throw attachmentError('此提交已失效', 'This submission has expired.');
        const receiptId = randomUUID();
        this.receipts.set(receiptId, { session, submissionId, attachment, live });
        ids.push(receiptId);
        return { type: 'file', receiptId };
      },
      dispose: () => {
        open = false;
        for (const id of ids) {
          if (this.receipts.get(id)?.submissionId === submissionId) this.receipts.delete(id);
        }
      },
    };
  }
}

const terminalFileReceipts = new WeakMap<Context, CommandFileReceipts>();

export function installCommandFileReceipts(ctx: Context): void {
  ctx.inject(['commands'], scope => {
    const receipts = new CommandFileReceipts();
    scope.effect(() => {
      const unregister = scope.commands.registerFileReceiptResolver(receipts.resolve);
      terminalFileReceipts.set(ctx, receipts);
      return () => {
        terminalFileReceipts.delete(ctx);
        unregister();
      };
    }, 'dsh-build: command file receipts');
  });
}

export function beginCommandFiles(ctx: Context, session: Session, submissionId: string, live: () => boolean) {
  const receipts = terminalFileReceipts.get(ctx);
  if (receipts === undefined) throw attachmentError('命令文件附件服务不可用', 'Command file attachments are unavailable.');
  return receipts.begin(session, submissionId, live);
}

const pendingCommands = new WeakMap<LiveSessionEntry, Set<AbortController>>();

export function trackCommandAdmission(entry: LiveSessionEntry): { signal: AbortSignal; cancel(): boolean; dispose(): void } {
  const controller = new AbortController();
  let pending = pendingCommands.get(entry);
  if (pending === undefined) {
    pending = new Set();
    pendingCommands.set(entry, pending);
  }
  const batch = pending;
  batch.add(controller);
  return {
    signal: controller.signal,
    cancel: () => {
      if (controller.signal.aborted || !batch.has(controller)) return false;
      controller.abort(attachmentError('已取消准备', 'Preparation cancelled.'));
      return true;
    },
    dispose: () => { batch.delete(controller); },
  };
}

export function cancelCommandAdmissions(entry: LiveSessionEntry): void {
  const pending = pendingCommands.get(entry);
  pendingCommands.delete(entry);
  if (pending !== undefined) {
    for (const controller of pending) {
      controller.abort(attachmentError('提交所属会话已切换', 'The receiving session has changed.'));
    }
  }
}

function attachmentError(zh: string, en: string): Error {
  return new Error(uiLocale() === 'zh' ? zh : en);
}

function inside(root: string, path: string): boolean {
  const name = relative(root, path);
  return name !== '' && name !== '..' && !name.startsWith('..' + sep) && !isAbsolute(name);
}

export async function saveSelectedFile(
  ctx: Context,
  agent: Agent,
  candidate: SelectedFile,
  signal: AbortSignal,
  live: () => boolean,
): Promise<FileAttachmentRef> {
  const scope = agent.ctx ?? ctx;
  const files = scope.get('fileReferences') as FileReferenceServiceLike | undefined;
  const workingDirectory = scope.get('workingDirectory') as WorkingDirectoryLike | undefined;
  const store = scope.get('attachments') as AttachmentStore | undefined;
  if (files === undefined || workingDirectory === undefined || store === undefined) {
    throw attachmentError('文件附件服务不可用', 'File attachments are unavailable.');
  }
  const unavailable = () => attachmentError('无法读取所选文件，请重新选择', 'The selected file is unavailable. Select it again.');
  const { path } = candidate;
  if (typeof path !== 'string' || path.length === 0 || path.includes('\0') || isAbsolute(path)) throw unavailable();
  const cwd = await workingDirectory.ensure(agent, signal);
  const offered = await files.list(agent, path, signal);
  if (!offered.some(file => file.kind === 'file' && file.path === path)
      || await workingDirectory.ensure(agent, signal) !== cwd) throw unavailable();
  const root = await realpath(cwd);
  const requested = resolve(root, path);
  if (!inside(root, requested)) throw unavailable();
  const canonical = await realpath(requested).catch(() => { throw unavailable(); });
  // Local discovery only offers regular files. Reject substituted symlinks.
  if (canonical !== requested || !live()) throw unavailable();
  signal.throwIfAborted();
  const handle = await open(canonical, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK)
    .catch(() => { throw unavailable(); });
  try {
    const opened = await handle.stat();
    const checked = await stat(await realpath(requested));
    if (!opened.isFile() || opened.dev !== checked.dev || opened.ino !== checked.ino
        || await realpath(requested) !== requested || !live()) throw unavailable();
    signal.throwIfAborted();
    const data = handle.createReadStream({ autoClose: false, end: Math.max(0, opened.size - 1), signal });
    async function* chunks(): AsyncIterable<Uint8Array> {
      if (opened.size === 0) return;
      for await (const chunk of data) {
        if (!live()) throw unavailable();
        yield chunk;
      }
    }
    try {
      return await store.saveFileStream({
        name: basename(path), data: chunks(), signal,
      });
    } finally {
      data.destroy();
    }
  } finally {
    await handle.close();
  }
}

export function commandImage(image: SubmitImagePayload): CommandSubmitAttachment {
  const { mediaType, data, name } = image;
  if (mediaType !== 'image/png' && mediaType !== 'image/jpeg'
      && mediaType !== 'image/webp' && mediaType !== 'image/gif') {
    throw attachmentError('图片格式不受支持', 'Unsupported image type.');
  }
  return { type: 'image', mediaType, data, ...(name === undefined ? {} : { name }) };
}
