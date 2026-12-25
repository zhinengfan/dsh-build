const common = new Set([
    'PATH', 'HOME', 'TMPDIR', 'LANG', 'LC_ALL', 'LC_CTYPE', 'LC_MESSAGES',
    'TERM', 'TERM_PROGRAM', 'TMUX', 'TMUX_PANE', 'SSH_CLIENT', 'SSH_CONNECTION', 'SSH_TTY',
    'DISPLAY', 'WAYLAND_DISPLAY', 'XDG_RUNTIME_DIR',
]);
const orca = new Set(['ORCA_PANE_KEY', 'ORCA_WORKTREE_ID', 'ORCA_ENDPOINT', 'ORCA_ENVIRONMENT']);
export function helperEnv(source = process.env, forOrca = false) {
    return Object.fromEntries(Object.entries(source).filter(([key]) => common.has(key) || (forOrca && orca.has(key))));
}
//# sourceMappingURL=helper-env.js.map