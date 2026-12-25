import { helperEnv } from './helper-env.js';
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdtemp, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { t } from '../i18n.js';
import { RESYNC_CONTROL_SEQ, type NativeBinding, type TuiAction } from '../types.js';

export interface CopyHostOptions {
  platform?: NodeJS.Platform;
  run?: (command: string, args: string[], text: string, signal: AbortSignal) => Promise<boolean>;
  tempDir?: string;
}

type CopyResult = { kind: 'clipboard' } | { kind: 'file'; path: string }
  | { kind: 'sent' } | { kind: 'failed'; reason: string };

type Target = { native: NativeBinding; connected(): boolean };
type Request = { text: string; target?: Target; options?: CopyHostOptions } & (
  | { kind: 'manual' }
  | { kind: 'selection'; target: Target }
);

function run(command: string, args: string[], text: string, signal: AbortSignal): Promise<boolean> {
  return new Promise(resolve => {
    const child = spawn(command, args, { env: helperEnv(), stdio: ['pipe', 'ignore', 'ignore'], signal });
    let failed = false;
    child.on('error', () => { failed = true; });
    child.stdin.on('error', () => { failed = true; });
    child.on('close', code => resolve(!failed && code === 0));
    child.stdin.end(text, 'utf8');
  });
}

async function writeLocal(text: string, options: CopyHostOptions, signal: AbortSignal) {
  const platform = options.platform ?? process.platform;
  const attempts: [string, string[]][] = platform === 'darwin' ? [['pbcopy', []]]
    : platform === 'win32' ? [['clip.exe', []]]
    : [['wl-copy', []], ['xclip', ['-selection', 'clipboard']]];
  for (const [command, args] of attempts) {
    signal.throwIfAborted();
    if (await (options.run ?? run)(command, args, text, signal)) return true;
  }
  return false;
}

type Receipt = Extract<TuiAction, { type: 'terminal-copy-result' }>;
type Job = { request: Request; remote: boolean; resolve(result: CopyResult): void };

export class ClipboardLane {
  private readonly queue: Job[] = [];
  private active?: AbortController;
  private pending?: { native: NativeBinding; id: string; finish(result: CopyResult): void };

  constructor(private readonly timeoutMs = 2000) {}

  enqueue(request: Request): Promise<CopyResult> {
    if (!request.text.length) return Promise.resolve({ kind: 'failed', reason: t('copy.empty') });
    if (this.active?.signal.aborted) return Promise.resolve({ kind: 'failed', reason: t('copy.timeout') });
    const remote = !!(process.env.SSH_CLIENT || process.env.SSH_CONNECTION || process.env.SSH_TTY || process.env.TMUX);
    return new Promise(resolve => {
      this.queue.push({ request, remote, resolve });
      this.start();
    });
  }

  private start() {
    if (this.active) return;
    const job = this.queue.shift();
    if (!job) return;
    const controller = this.active = new AbortController();
    const timer = setTimeout(() => {
      controller.abort();
      const failure = { kind: 'failed', reason: t('copy.timeout') } satisfies CopyResult;
      job.resolve(failure);
      for (const waiting of this.queue.splice(0)) waiting.resolve(failure);
      // A timeout reports failure. Only child close or a matching terminal receipt releases the lane.
    }, this.timeoutMs);
    void this.write(job, controller.signal).catch((error: unknown): CopyResult => ({
      kind: 'failed', reason: error instanceof Error ? error.message : String(error),
    })).then(result => {
      clearTimeout(timer);
      this.active = undefined;
      job.resolve(result);
      this.start();
    });
  }

  private async write({ request, remote }: Job, signal: AbortSignal): Promise<CopyResult> {
    const { target, text, options = {} } = request;
    if (target && !target.connected()) return { kind: 'failed', reason: t('copy.disconnected') };
    if ((!remote || !target) && await writeLocal(text, options, signal)) return { kind: 'clipboard' };
    signal.throwIfAborted();
    if (target) {
      if (!target.connected()) return { kind: 'failed', reason: t('copy.disconnected') };
      const result = await this.terminal(target.native, text);
      if (result.kind !== 'failed' || request.kind === 'selection') return result;
      signal.throwIfAborted();
    }
    const dir = await mkdtemp(join(options.tempDir ?? tmpdir(), 'dsh-build-copy-'));
    const path = join(dir, 'selection.txt');
    await writeFile(path, text, { encoding: 'utf8', mode: 0o600, flag: 'wx' });
    return { kind: 'file', path };
  }

  private terminal(native: NativeBinding, text: string): Promise<CopyResult> {
    // Keep the base64 payload and OSC 52 envelope within 100,000 bytes.
    if (Buffer.byteLength(text) > 74_991) return Promise.resolve({ kind: 'failed', reason: t('copy.large') });
    const id = randomUUID();
    return new Promise<CopyResult>(finish => {
      this.pending = { native, id, finish };
      native.pushEvents([{ seq: RESYNC_CONTROL_SEQ, control: true, kind: 'terminal_copy',
        payload: { requestId: id, text } }]);
    }).finally(() => { this.pending = undefined; });
  }

  receive(native: NativeBinding | null, action: Receipt) {
    const pending = this.pending;
    if (!pending || pending.native !== native || pending.id !== action.requestId) return;
    if (action.status === 'sent') pending.finish({ kind: 'sent' });
    if (action.status === 'failed') pending.finish({ kind: 'failed', reason: action.reason || t('copy.disconnected') });
  }
}

export const clipboard = new ClipboardLane();

export function copyTextForUser(text: string, options?: CopyHostOptions) {
  return clipboard.enqueue({ kind: 'manual', text, options });
}
