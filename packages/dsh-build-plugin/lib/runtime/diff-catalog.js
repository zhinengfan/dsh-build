import { constants } from 'node:fs';
import { open, realpath, stat } from 'node:fs/promises';
import { basename, relative, resolve } from 'node:path';
import { t } from '../i18n.js';
import { RESYNC_CONTROL_SEQ } from '../types.js';
import { cleanDisplayText, gitChanges as git, inside, inspectChangeFile, maxDiffBytes, previewAllowed, previewBudget, previewIssue, unavailable, } from './change-safety.js';
import { parseOrcaFile, runOrcaFile } from './orca-file.js';
import { RepoIdentityResolver } from './repo-identity.js';
function diffArgs(staged) {
    return ['diff', '--no-ext-diff', '--no-textconv', '--no-color', '--find-renames', ...(staged ? ['--cached'] : [])];
}
function parseCounts(stats) {
    const counts = new Map();
    const parts = stats.split('\0');
    for (let i = 0; i < parts.length; i++) {
        const row = parts[i];
        const match = /^(\d+|-)\t(\d+|-)\t(.*)$/s.exec(row);
        if (!match)
            continue;
        // With -z a rename has an empty path followed by the old and new names.
        if (!match[3])
            i += 2;
        const name = match[3] || parts[i];
        if (name)
            counts.set(name, {
                added: Number(match[1]) || 0, deleted: Number(match[2]) || 0, binary: match[1] === '-',
            });
    }
    return counts;
}
const untrackedLimit = 256 * 1024;
async function untrackedPreview(target) {
    if (await realpath(target) !== target)
        return unavailable('restricted');
    const file = await open(target, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK);
    try {
        const info = await file.stat();
        if (!info.isFile() || await realpath(target) !== target)
            return unavailable('restricted');
        if (info.size > untrackedLimit)
            return unavailable('oversized');
        if (info.size > previewBudget)
            return unavailable('restricted');
        const buffer = Buffer.alloc(info.size);
        const { bytesRead } = await file.read(buffer);
        if (bytesRead !== info.size)
            return unavailable('incomplete');
        const text = buffer.toString('utf8', 0, bytesRead);
        if (!text)
            return unavailable('no-text');
        if (text.includes('\0'))
            return unavailable('binary');
        const lines = text.split(/\r?\n/);
        if (lines.at(-1) === '')
            lines.pop();
        if (!previewAllowed([{ lines }]))
            return unavailable('restricted');
        const body = lines.slice(0, 11).map(line => '+' + line);
        return { lines: [`A  @@ -0,0 +1,${lines.length} @@`, ...body].map(previewLine) };
    }
    finally {
        await file.close();
    }
}
function previewLine(line) {
    return cleanDisplayText(line.slice(0, 160)).replace(/[\ud800-\udbff]$/u, '�');
}
export async function listDiffEntries(cwd, staged = false, signal) {
    signal?.throwIfAborted();
    const repo = await new RepoIdentityResolver().resolve(cwd, 'roots');
    signal?.throwIfAborted();
    const dir = repo.dir ?? cwd;
    const root = repo.worktreeRoot ?? dir;
    const entries = new Map();
    let notice;
    if (!repo.worktreeRoot) {
        notice = t(repo.repoStatus === 'not-git' ? 'diff.noGit' : 'diff.failed');
    }
    else
        try {
            const [status, stats, cached] = await Promise.all([
                git(root, ['status', '--porcelain=v1', '--renames', '-z', '--untracked-files=all'], signal),
                staged ? '' : git(root, [...diffArgs(false), '--numstat', '-z'], signal),
                git(root, [...diffArgs(true), '--numstat', '-z'], signal),
            ]);
            const counts = parseCounts(stats);
            const cachedCounts = parseCounts(cached);
            const rows = status.split('\0');
            for (let i = 0; i < rows.length; i++) {
                const row = rows[i];
                if (/[RC]/.test(row.slice(0, 2)))
                    i++;
                const useIndex = staged || row[1] === ' ';
                const code = row[useIndex ? 0 : 1];
                if (!code || code === ' ' || (staged && code === '?'))
                    continue;
                const name = row.slice(3);
                const path = relative(dir, resolve(root, name));
                const count = (useIndex ? cachedCounts : counts).get(name);
                const entry = {
                    path, display: cleanDisplayText(path), source: 'git', staged: useIndex,
                    status: code === 'R' || code === 'A' || code === 'D' || code === '?' ? code : 'M',
                    added: count?.added ?? 0, deleted: count?.deleted ?? 0,
                    binary: !!count?.binary, oversized: false,
                    previewable: !!count && (code !== 'R' || !!(count.added || count.deleted)),
                };
                entries.set(path, entry);
            }
        }
        catch {
            notice = t('diff.failed');
        }
    const files = [...entries.values()];
    for (let start = 0; start < files.length; start += 32) {
        signal?.throwIfAborted();
        await Promise.all(files.slice(start, start + 32).map(async (entry) => {
            // Actions resolve against the session cwd. Above or below the root, keep
            // the label short but send an unambiguous absolute target.
            if (dir !== root)
                entry.path = resolve(dir, entry.path);
            const target = resolve(dir, entry.path);
            let issue = previewIssue(entry);
            try {
                const checked = await inspectChangeFile(target, root, entry.status === 'D');
                if (checked.issue || checked.target !== target)
                    issue = 'restricted';
                else if ((checked.info?.size ?? 0) > (entry.status === '?' ? untrackedLimit : maxDiffBytes)) {
                    issue = 'oversized';
                }
                else if (!issue && entry.status === '?') {
                    issue = (await untrackedPreview(target)).unavailable;
                }
                else if (!issue && !entry.previewable) {
                    issue = 'no-text';
                }
            }
            catch {
                issue = 'restricted';
            }
            entry.oversized ||= issue === 'oversized';
            entry.binary ||= issue === 'binary';
            entry.previewable = !issue;
            if (issue)
                entry.unavailable = issue;
        }));
    }
    if (!files.length && !notice)
        notice = t('diff.empty');
    return { entries: files, worktree: cleanDisplayText(basename(root)), staged, ...(notice && { notice }) };
}
export async function readDiffPreview(cwd, path, staged, signal) {
    try {
        const repo = await new RepoIdentityResolver().resolve(cwd, 'roots');
        const root = repo.worktreeRoot;
        const target = resolve(repo.dir ?? cwd, path);
        if (!root)
            return unavailable(repo.repoStatus === 'not-git' ? 'no-git' : 'incomplete');
        if (!inside(root, target) || previewIssue({ path: target }))
            return unavailable('restricted');
        const checked = await inspectChangeFile(target, root, true).catch(() => undefined);
        if (!checked || checked.issue || checked.target !== target)
            return unavailable('restricted');
        if ((checked.info?.size ?? 0) > maxDiffBytes)
            return unavailable('oversized');
        const name = relative(root, target);
        const diff = await git(root, [...diffArgs(staged), '--', name], signal);
        if (!diff && !staged && checked.info) {
            const other = await git(root, ['ls-files', '--others', '--exclude-standard', '-z', '--', name], signal);
            if (other === name + '\0')
                return await untrackedPreview(target);
        }
        if (diff.length > previewBudget)
            return unavailable('restricted');
        const lines = diff.split('\n');
        if (diff.includes('\0') || lines.some(line => line.startsWith('Binary files ')))
            return unavailable('binary');
        if (!previewAllowed([{ lines }]))
            return unavailable('restricted');
        const start = lines.findIndex(line => line.startsWith('@@ '));
        if (start < 0)
            return unavailable('no-text');
        const preview = lines.slice(start, start + 12);
        if (preview.at(-1) === '')
            preview.pop();
        return { lines: preview.map(previewLine) };
    }
    catch (error) {
        const code = error?.code;
        if (code === 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER')
            return unavailable('oversized');
        return unavailable(code === 'EACCES' || code === 'EPERM' ? 'restricted' : 'incomplete');
    }
}
const requests = new WeakMap();
function requestsFor(session) {
    let state = requests.get(session);
    if (!state)
        requests.set(session, state = { revision: 0 });
    return state;
}
export async function runDiffCommand(session, cwd, input, push, signal, revision = 0) {
    const args = parseOrcaFile('diff', input);
    if (!args)
        return { kind: 'error', text: t('cmd.diff.usage') };
    const state = requestsFor(session);
    state.list?.abort();
    state.preview?.controller.abort();
    state.revision = Math.max(state.revision, revision);
    const controller = state.list = new AbortController();
    const active = signal ? AbortSignal.any([signal, controller.signal]) : controller.signal;
    const success = { kind: 'success' };
    const query = args.path;
    try {
        let directory = false;
        if (query) {
            const repo = await new RepoIdentityResolver().resolve(cwd, 'roots');
            if (!repo.worktreeRoot)
                return await runOrcaFile('diff', args, cwd, active);
            const path = resolve(repo.dir ?? cwd, query);
            if (inside(repo.worktreeRoot, path)) {
                const info = await stat(path).catch(() => undefined);
                if (info?.isFile())
                    return await runOrcaFile('diff', args, cwd, active);
                directory = !!info?.isDirectory();
            }
        }
        const catalog = await listDiffEntries(cwd, args.staged, active);
        active.throwIfAborted();
        if (query && !directory) {
            const matches = catalog.entries.filter(entry => entry.path.toLowerCase().includes(query.toLowerCase())
                || entry.display.toLowerCase().includes(query.toLowerCase()));
            const exact = catalog.entries.find(entry => resolve(cwd, entry.path) === resolve(cwd, query));
            const match = exact ?? (matches.length === 1 ? matches[0] : undefined);
            if (match)
                return await runOrcaFile('diff', { ...args, path: match.path, staged: match.staged }, cwd, active);
            if (!matches.length)
                return { kind: 'error', text: t('orca.file.missing', { path: cleanDisplayText(query) }) };
        }
        state.revision = revision || state.revision + 1;
        push({ kind: 'diff_picker', control: true, seq: RESYNC_CONTROL_SEQ,
            payload: { ...catalog, open: true, revision: state.revision, ...(query && { initialQuery: query }) } });
        return success;
    }
    catch {
        return active.aborted ? success : { kind: 'error', text: t('diff.failed') };
    }
    finally {
        if (state.list === controller)
            state.list = undefined;
    }
}
export async function diffPickerAction(session, cwd, action, push) {
    const state = requestsFor(session);
    const staged = !!action.values?.staged;
    if (action.scope === 'refresh') {
        if (action.revision !== undefined && action.revision <= state.revision)
            return;
        await runDiffCommand(session, cwd, staged ? '--staged' : '', push, undefined, action.revision);
        return;
    }
    if (action.scope === 'cancel' && action.requestId && action.requestId !== state.preview?.id)
        return;
    state.preview?.controller.abort();
    if (action.scope === 'close')
        state.list?.abort();
    if (action.scope !== 'preview')
        return;
    const { requestId, text: path } = action;
    const controller = new AbortController();
    state.preview = { id: requestId, controller };
    const preview = await readDiffPreview(cwd, path, staged, controller.signal);
    if (state.preview?.controller === controller)
        state.preview = undefined;
    if (!controller.signal.aborted)
        push({ kind: 'diff_preview', control: true, seq: RESYNC_CONTROL_SEQ,
            payload: { requestId, path, staged, ...preview } });
}
//# sourceMappingURL=diff-catalog.js.map