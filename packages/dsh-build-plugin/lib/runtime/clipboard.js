import { helperEnv } from './helper-env.js';
import { spawn } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdtemp, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { t } from '../i18n.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
function run(command, args, text, signal) {
    return new Promise(resolve => {
        const child = spawn(command, args, { env: helperEnv(), stdio: ['pipe', 'ignore', 'ignore'], signal });
        let failed = false;
        child.on('error', () => { failed = true; });
        child.stdin.on('error', () => { failed = true; });
        child.on('close', code => resolve(!failed && code === 0));
        child.stdin.end(text, 'utf8');
    });
}
async function writeLocal(text, options, signal) {
    const platform = options.platform ?? process.platform;
    const attempts = platform === 'darwin' ? [['pbcopy', []]]
        : platform === 'win32' ? [['clip.exe', []]]
            : [['wl-copy', []], ['xclip', ['-selection', 'clipboard']]];
    for (const [command, args] of attempts) {
        signal.throwIfAborted();
        if (await (options.run ?? run)(command, args, text, signal))
            return true;
    }
    return false;
}
export class ClipboardLane {
    timeoutMs;
    queue = [];
    active;
    pending;
    constructor(timeoutMs = 2000) {
        this.timeoutMs = timeoutMs;
    }
    enqueue(request) {
        if (!request.text.length)
            return Promise.resolve({ kind: 'failed', reason: t('copy.empty') });
        if (this.active?.signal.aborted)
            return Promise.resolve({ kind: 'failed', reason: t('copy.timeout') });
        const remote = !!(process.env.SSH_CLIENT || process.env.SSH_CONNECTION || process.env.SSH_TTY || process.env.TMUX);
        return new Promise(resolve => {
            this.queue.push({ request, remote, resolve });
            this.start();
        });
    }
    start() {
        if (this.active)
            return;
        const job = this.queue.shift();
        if (!job)
            return;
        const controller = this.active = new AbortController();
        const timer = setTimeout(() => {
            controller.abort();
            const failure = { kind: 'failed', reason: t('copy.timeout') };
            job.resolve(failure);
            for (const waiting of this.queue.splice(0))
                waiting.resolve(failure);
            // A timeout reports failure. Only child close or a matching terminal receipt releases the lane.
        }, this.timeoutMs);
        void this.write(job, controller.signal).catch((error) => ({
            kind: 'failed', reason: error instanceof Error ? error.message : String(error),
        })).then(result => {
            clearTimeout(timer);
            this.active = undefined;
            job.resolve(result);
            this.start();
        });
    }
    async write({ request, remote }, signal) {
        const { target, text, options = {} } = request;
        if (target && !target.connected())
            return { kind: 'failed', reason: t('copy.disconnected') };
        if ((!remote || !target) && await writeLocal(text, options, signal))
            return { kind: 'clipboard' };
        signal.throwIfAborted();
        if (target) {
            if (!target.connected())
                return { kind: 'failed', reason: t('copy.disconnected') };
            const result = await this.terminal(target.native, text);
            if (result.kind !== 'failed' || request.kind === 'selection')
                return result;
            signal.throwIfAborted();
        }
        const dir = await mkdtemp(join(options.tempDir ?? tmpdir(), 'dsh-build-copy-'));
        const path = join(dir, 'selection.txt');
        await writeFile(path, text, { encoding: 'utf8', mode: 0o600, flag: 'wx' });
        return { kind: 'file', path };
    }
    terminal(native, text) {
        // Keep the base64 payload and OSC 52 envelope within 100,000 bytes.
        if (Buffer.byteLength(text) > 74_991)
            return Promise.resolve({ kind: 'failed', reason: t('copy.large') });
        const id = randomUUID();
        return new Promise(finish => {
            this.pending = { native, id, finish };
            native.pushEvents([{ seq: RESYNC_CONTROL_SEQ, control: true, kind: 'terminal_copy',
                    payload: { requestId: id, text } }]);
        }).finally(() => { this.pending = undefined; });
    }
    receive(native, action) {
        const pending = this.pending;
        if (!pending || pending.native !== native || pending.id !== action.requestId)
            return;
        if (action.status === 'sent')
            pending.finish({ kind: 'sent' });
        if (action.status === 'failed')
            pending.finish({ kind: 'failed', reason: action.reason || t('copy.disconnected') });
    }
}
export const clipboard = new ClipboardLane();
export function copyTextForUser(text, options) {
    return clipboard.enqueue({ kind: 'manual', text, options });
}
//# sourceMappingURL=clipboard.js.map