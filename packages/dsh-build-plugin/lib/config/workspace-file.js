import { closeSync, constants, fstatSync, lstatSync, mkdirSync, openSync, readSync, realpathSync } from 'node:fs';
import { basename, dirname, join, resolve } from 'node:path';
import { withFileLock, writeFileAtomic } from '@deepseek-ai/dsh-atomic-write';
export const WORKSPACE_SETTINGS_FILE = 'settings.yaml';
const MAX_BYTES = 1024 * 1024;
function checkSize(bytes) {
    if (bytes > MAX_BYTES)
        throw new Error('Project settings exceed 1 MiB');
}
function ifPresent(path, operation) {
    try {
        return operation();
    }
    catch (error) {
        if (error instanceof Error && 'code' in error && error.code === 'ENOENT' &&
            !lstatSync(path, { throwIfNoEntry: false }))
            return undefined;
        throw error;
    }
}
function openExisting(path, flags) {
    return ifPresent(path, () => openSync(path, constants.O_RDONLY | constants.O_NOFOLLOW | flags));
}
function openDirectory(file, create) {
    const parent = dirname(resolve(file));
    if (basename(parent) !== '.dsh-build' || basename(file) !== WORKSPACE_SETTINGS_FILE) {
        throw new Error('Invalid project settings path');
    }
    const cwd = dirname(parent);
    const root = create ? realpathSync(cwd) : ifPresent(cwd, () => realpathSync(cwd));
    if (!root)
        return undefined;
    const dir = join(root, '.dsh-build');
    const path = join(dir, WORKSPACE_SETTINGS_FILE);
    if (create)
        mkdirSync(dir, { recursive: true, mode: 0o700 });
    const fd = openExisting(dir, constants.O_DIRECTORY);
    if (fd === undefined)
        return undefined;
    const inspect = () => {
        const opened = fstatSync(fd);
        const current = lstatSync(dir);
        if (!current.isDirectory() || current.dev !== opened.dev || current.ino !== opened.ino ||
            realpathSync(dir) !== dir)
            throw new Error('Unsafe project settings path');
        const target = lstatSync(path, { throwIfNoEntry: false });
        if (target && !target.isFile())
            throw new Error('Unsafe project settings path');
        return target;
    };
    function read() {
        inspect();
        const input = openExisting(path, constants.O_NONBLOCK);
        if (input === undefined) {
            if (inspect())
                throw new Error('Project settings changed during read');
            return undefined;
        }
        try {
            const opened = fstatSync(input);
            const target = inspect();
            if (!opened.isFile() || target?.dev !== opened.dev || target.ino !== opened.ino) {
                throw new Error('Unsafe project settings path');
            }
            checkSize(opened.size);
            const chunks = [];
            const chunk = Buffer.allocUnsafe(64 * 1024);
            let total = 0;
            while (true) {
                const count = readSync(input, chunk, 0, Math.min(chunk.length, MAX_BYTES + 1 - total), null);
                if (!count)
                    break;
                total += count;
                checkSize(total);
                chunks.push(Buffer.from(chunk.subarray(0, count)));
            }
            return Buffer.concat(chunks, total).toString('utf8');
        }
        finally {
            closeSync(input);
        }
    }
    return { fd, path, inspect, read };
}
export function readWorkspaceFile(file) {
    const dir = openDirectory(file, false);
    if (!dir)
        return undefined;
    try {
        return dir.read();
    }
    finally {
        closeSync(dir.fd);
    }
}
export async function writeWorkspaceSettings(file, edit) {
    const dir = openDirectory(file, true);
    if (!dir)
        throw new Error('Project settings directory disappeared');
    try {
        const { path, inspect } = dir;
        function check() {
            const target = inspect();
            return target ? target.mode & 0o777 : 0o600;
        }
        check();
        await withFileLock(path, async () => {
            const data = edit(dir.read());
            if (data === undefined)
                return;
            checkSize(Buffer.byteLength(data));
            await writeFileAtomic(path, data, { mode: check() });
        });
    }
    finally {
        closeSync(dir.fd);
    }
}
//# sourceMappingURL=workspace-file.js.map