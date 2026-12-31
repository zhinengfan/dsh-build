import { helperEnv } from './helper-env.js';
import { diagnosticText } from './model-diagnostics.js';
import { execFile } from 'node:child_process';
import { access, lstat, realpath, stat } from 'node:fs/promises';
import { isAbsolute, relative, resolve, sep } from 'node:path';
import { promisify } from 'node:util';
import { cleanDisplayText, gitChanges, inside, inspectChangeFile, missing } from './change-safety.js';
import { t } from '../i18n.js';
import { RepoIdentityResolver } from './repo-identity.js';
export function parseOrcaFile(action, input) {
    let path;
    let flags = true;
    let explicitFocus = false;
    let staged;
    const token = /(?:"([^"]*)"|'([^']*)'|([^\s"']+))(?:\s+|$)/y;
    const line = input.trim();
    while (token.lastIndex < line.length) {
        const match = token.exec(line);
        if (!match)
            return;
        const value = match[1] ?? match[2] ?? match[3];
        const flag = flags && match[3];
        if (flag === '--')
            flags = false;
        else if (flag === '--focus' && !explicitFocus)
            explicitFocus = true;
        else if (action === 'diff' && flag === '--staged' && !staged)
            staged = true;
        else if (!value || (flag && flag.startsWith('-')) || path !== undefined)
            return;
        else
            path = value;
    }
    if (path || (action === 'diff' && (!line || line === '--staged')))
        return { path: path ?? '', staged };
}
function record(value) {
    return !!value && typeof value === 'object' && !Array.isArray(value);
}
function localWorkspace(output) {
    if (!record(output) || typeof output.stdout !== 'string')
        return;
    let response;
    try {
        response = JSON.parse(output.stdout);
    }
    catch {
        return;
    }
    if (!record(response) || response.ok !== true || !record(response.result))
        return;
    const tree = response.result.worktree;
    if (!record(tree) || tree.hostId !== 'local' || typeof tree.path !== 'string' || !isAbsolute(tree.path))
        return;
    const { address, taskFolderRoot, environment, identity } = tree;
    if (!record(address) || address.environment !== 'local' || typeof address.worktree !== 'string'
        || (environment != null && (!record(environment) || environment.id !== 'local'))
        || (identity != null && (!record(identity) || identity.executionHostId !== 'local'))
        || (taskFolderRoot != null && taskFolderRoot !== tree.path))
        return;
    const selector = address.worktree;
    if (!/^identity:wt2:local:[^\s]+$/.test(selector)) {
        const id = selector.replace(/^id:/, '');
        if (tree.id != null && tree.id !== id)
            return;
        if (!/^folder:[^:\s]+$/.test(id)) {
            const repo = /^id:([^:\s]+)::(.+)$/s.exec(selector);
            if (!repo || repo[2] !== tree.path || (tree.repoId != null && tree.repoId !== repo[1]))
                return;
        }
    }
    return { selector, path: tree.path, id: tree.id };
}
export async function runOrcaFile(action, input, cwd, signal, deps = {
    env: {
        ...helperEnv(process.env, true),
        ORCA_CLI_COMMAND: process.env.ORCA_CLI_COMMAND,
        ORCA_PAIRING_CODE: process.env.ORCA_PAIRING_CODE,
    }, stat, lstat, realpath, access, git: gitChanges, execFile: promisify(execFile),
    probe: (dir) => new RepoIdentityResolver().resolve(dir, 'roots'),
}) {
    const fail = (text) => ({ kind: 'error', text });
    const args = typeof input === 'string' ? parseOrcaFile(action, input) : input;
    if (!args?.path)
        return fail(t(action === 'diff' ? 'cmd.diff.usage' : 'orca.file.invalid'));
    const { env } = deps;
    const id = env.ORCA_WORKTREE_ID?.trim();
    if (env.TERM_PROGRAM?.toLowerCase() !== 'orca' && !id && !env.ORCA_PANE_KEY?.trim()) {
        return fail(t('orca.file.context'));
    }
    if (env.ORCA_PAIRING_CODE?.trim() || (env.ORCA_ENVIRONMENT?.trim() && env.ORCA_ENVIRONMENT.trim() !== 'local')) {
        return fail(t('orca.file.unverified'));
    }
    const repo = await deps.probe(cwd).catch(() => undefined);
    if (repo?.dirStatus !== 'dir')
        return fail(t('orca.file.root'));
    if (repo.repoStatus === 'not-git' && !repo.worktreeRoot && !repo.commonDir) {
        action = 'open';
    }
    else if (repo.repoStatus !== 'repo' || !repo.worktreeRoot) {
        return fail(t('orca.file.root'));
    }
    const label = cleanDisplayText(args.path);
    const rejectPath = () => fail(t('orca.file.outside', { path: label }));
    const cmd = env.ORCA_CLI_COMMAND?.trim() || 'orca';
    if (cmd !== 'orca' && (!isAbsolute(cmd) || !cmd.endsWith('/orca') || cmd.includes('\0'))) {
        return fail(t('orca.file.unverified'));
    }
    const options = { cwd, env: helperEnv(env, true), timeout: 5000, signal };
    try {
        const workspace = localWorkspace(await deps.execFile(cmd, ['worktree', 'current', '--json'], options));
        if (!workspace)
            return fail(t('orca.file.unverified'));
        if (id && id !== workspace.selector && id.replace(/^id:/, '') !== workspace.id)
            return rejectPath();
        const root = await deps.realpath(workspace.path).catch(() => undefined);
        const dir = await deps.realpath(cwd).catch(() => undefined);
        if (!root || !dir || (repo.dir && repo.dir !== dir))
            return fail(t('orca.file.unverified'));
        if (root !== dir && !inside(root, dir))
            return rejectPath();
        const path = resolve(dir, args.path);
        const gitRoot = repo.worktreeRoot ? await deps.realpath(repo.worktreeRoot).catch(() => undefined) : root;
        if (!gitRoot)
            return fail(t('orca.file.unverified'));
        if (!inside(root, path) || !inside(gitRoot, path))
            return rejectPath();
        // The workspace may itself be a subdirectory of the Git worktree.
        const fileRoot = inside(gitRoot, root) ? root : gitRoot;
        let file;
        try {
            file = await inspectChangeFile(path, fileRoot, action === 'diff', deps);
        }
        catch (error) {
            return fail(t(missing(error) ? 'orca.file.missing' : 'orca.file.access', { path: label }));
        }
        if (file.issue === 'outside')
            return rejectPath();
        if (file.issue === 'notFile')
            return fail(t('orca.file.notFile', { path: label }));
        const { target, info } = file;
        const rel = relative(root, target).split(sep).join('/');
        const argv = ['file', action, `--path=${rel}`, `--worktree=${workspace.selector}`];
        if (action === 'diff') {
            // Picker rows already identify their side. A direct path or timeline row
            // uses the index only when there is no unstaged change.
            let staged = args.staged;
            if (staged === undefined || !info) {
                const status = await deps.git(cwd, ['status', '--porcelain=v1', '-z', '--', target], signal).catch(() => '');
                staged ??= status[1] === ' ';
                if (!info && status[staged ? 0 : 1] !== 'D')
                    return fail(t('orca.file.missing', { path: label }));
            }
            if (staged)
                argv.push('--staged');
        }
        // Recheck before opening, including after Git I/O. A symlink or file may have
        // been replaced while the commands were running.
        const current = await inspectChangeFile(path, fileRoot, action === 'diff', deps).catch(() => undefined);
        if (!current || current.issue || current.target !== target
            || !!current.info !== !!info || current.info?.dev !== info?.dev || current.info?.ino !== info?.ino
            || await deps.realpath(workspace.path).catch(() => undefined) !== root) {
            return fail(t('orca.file.unverified'));
        }
        signal?.throwIfAborted();
        argv.push('--focus');
        await deps.execFile(cmd, argv, options);
        return { kind: 'success', text: t(action === 'diff' ? 'cmd.diff.done' : 'orca.file.opened', { path: label }) };
    }
    catch (error) {
        if (signal?.aborted)
            return fail(t('orca.file.cancelled'));
        if (missing(error))
            return fail(t('orca.file.cli', { cmd: cleanDisplayText(cmd) }));
        if (error instanceof Error && 'killed' in error && error.killed)
            return fail(t('orca.file.timeout'));
        if (error instanceof Error && [error.message, 'stdout' in error && error.stdout, 'stderr' in error && error.stderr]
            .some(value => /invalid_relative_path|selector_not_found/.test(String(value))))
            return rejectPath();
        const detail = error instanceof Error
            ? ('stderr' in error && String(error.stderr).trim()) ||
                ('stdout' in error && String(error.stdout).trim()) || error.message
            : String(error);
        return fail(t('orca.file.failed', { detail: diagnosticText(detail).replace(/\s+/g, ' ').slice(0, 240) }));
    }
}
//# sourceMappingURL=orca-file.js.map