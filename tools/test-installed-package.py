"""Install a local archive in a disposable profile and exercise its real terminal."""
import argparse
import base64
from contextlib import contextmanager, suppress
import fcntl
import hashlib
import json
import os
from pathlib import Path
import pty
import select
import shutil
import signal
import subprocess
import tempfile
import termios
import time

from native_targets import TARGETS, binding_path, shipping_targets

PROFILE = 'mp-smoke'
API = """
const [path, key] = process.argv.slice(1)
const gnu = process.platform === 'linux' && process.report.getReport().header.glibcVersionRuntime
if (key !== process.platform + '-' + process.arch + (gnu ? '-gnu' : '')) process.exit(1)
const binding = require(path)
const methods = ['startTui', 'pushEvents', 'dispose', 'debugStats', 'beginHistoryBatch',
  'pushHistoryChunk', 'sealHistoryBatch', 'cancelHistoryBatch', 'historyPrefix', 'invalidateHistoryPrefix']
if (methods.some(name => typeof binding[name] !== 'function') || 'startTuiHeadless' in binding) process.exit(1)
binding.debugStats()
"""

# Exercise the same profile resolver as the launcher. A matching path or
# package version alone does not prove the host and plugin share instances.
SHARED_EXPORTS = r"""
import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { pathToFileURL } from 'node:url'

const [cli, installed, name] = process.argv.slice(1)
const host = import.meta.resolve('@deepseek-ai/dsh/profile-boot', pathToFileURL(cli).href)
const plugin = pathToFileURL(installed).href
const { prepareProfile, INSTALL_ANCHOR } = await import(host)
const { Context } = await import(import.meta.resolve('@deepseek-ai/cordis', host))
const boot = await import(import.meta.resolve('@deepseek-ai/dsh-app-boot', host))
const profile = prepareProfile(name)
assert.equal(profile.skippedBundles.length, 0)
assert.ok(profile.layers.some(layer => layer.packageName === '@dsh-build/tui'))
const manifest = JSON.parse(readFileSync(new URL('../package.json', plugin), 'utf8'))
assert.ok(!Object.hasOwn(manifest.engines, 'dsh'))
assert.equal(boot.evaluatePluginCompatibility(manifest), undefined)
for (const peer of ['@deepseek-ai/dsh', '@deepseek-ai/dsh-session']) {
  const copy = structuredClone(manifest)
  copy.peerDependencies[peer] = '0.0.0'
  const issue = boot.evaluatePluginCompatibility(copy)
  assert.equal(issue?.exempted, false)
  assert.deepEqual(issue.requirements, { [peer]: '0.0.0' })
}

const modules = {
  '@deepseek-ai/cordis': ['Context', 'Service', 'Fiber', 'resolveConfig'],
  '@deepseek-ai/schemastery': ['default'],
  '@deepseek-ai/dsh-agent': ['AgentRegistry', 'installModelSelection'],
  '@deepseek-ai/dsh-llm': ['BlockAssembler', 'createUserMessage', 'LlmAdapter'],
  '@deepseek-ai/dsh-session': ['SessionForkError', 'SessionId', 'KNOWN_SESSION_EVENT_TYPES'],
  '@deepseek-ai/dsh-tools/pipeline': ['ToolStep', 'AgentToolRegistry'],
  '@deepseek-ai/dsh-session-data': ['ReadonlyArraySessionData'],
  '@deepseek-ai/dsh-session-store': ['SessionStore', 'appendPluginRecord'],
  '@deepseek-ai/dsh-session-projection': ['SessionProjectionRegistry'],
  '@deepseek-ai/dsh-session-persistence': ['SessionAlreadyOwnedError'],
  '@deepseek-ai/dsh-user-questions': ['UserQuestionError'],
  '@deepseek-ai/dsh-attachment': ['admitEncodedImages'],
  '@deepseek-ai/dsh-api-terminal-controller': ['TerminalController'],
  '@deepseek-ai/dsh-session-query': ['SessionQueryEngine'],
  '@deepseek-ai/dsh-session-search': ['SessionSearchError'],
  '@deepseek-ai/dsh-settings': ['SettingsConflictError', 'SettingsForms'],
  '@deepseek-ai/dsh-workspace': ['WorkspaceSessionReleaseTimeoutError'],
  '@deepseek-ai/dsh-jobs': ['JobRegistry'],
  '@deepseek-ai/dsh-tool-present': ['apply'],
  '@deepseek-ai/dsh-file-reference-local': ['LocalFileReferenceService'],
  '@deepseek-ai/dsh-agent-preset-registry': ['AgentPresetRegistry'],
  '@deepseek-ai/dsh-authorization': ['AuthorizationDeclinedError'],
  '@deepseek-ai/dsh-tools': ['defineTool'],
  '@deepseek-ai/dsh-commands': ['parseCommand'],
  '@deepseek-ai/dsh-token-meter/client': ['deriveTurnTokenUsage'],
}
const ctx = new Context()
try {
  const resolution = await boot.createRuntimeResolution({ installAnchor: INSTALL_ANCHOR, profile })
  await ctx.plugin(boot.PluginPackages, { resolution })
  await import(plugin)
  let checked = 0
  for (const [specifier, keys] of Object.entries(modules)) {
    const a = await import(import.meta.resolve(specifier, host))
    const b = await import(import.meta.resolve(specifier, plugin))
    for (const key of keys) {
      const label = specifier + '.' + key
      assert.ok(a[key] !== null && ['function', 'object'].includes(typeof a[key]), label)
      assert.ok(Object.is(a[key], b[key]), label)
      checked++
    }
  }
  assert.equal(checked, 36)
} finally {
  await ctx.fiber.dispose()
}
"""


def require(ok, reason):
    if not ok:
        raise SystemExit(reason)


def environment(root, dsh):
    for name in ('home', 'work', 'dsh', 'tmp'):
        (root / name).mkdir(parents=True)
    return dict(HOME=str(root / 'home'), DSH_HOME=str(root / 'dsh'), TMPDIR=str(root / 'tmp'),
                PATH=str(dsh.parent) + os.pathsep + os.defpath, SHELL='/bin/bash',
                PNPM_HOME=str(root / 'home/pnpm'), pnpm_config_store_dir=str(root / 'home/store'),
                pnpm_config_package_import_method='copy', DSH_TELEMETRY_DISABLED='1',
                TERM='xterm-256color', COLORTERM='truecolor', LANG='en_US.UTF-8')


@contextmanager
def child(root, env, command, **streams):
    with subprocess.Popen(command, cwd=root / 'work', env=env, start_new_session=True,
                          stderr=subprocess.STDOUT, **streams) as proc:
        try:
            yield proc
        finally:
            exited = proc.poll() is not None
            with suppress(ProcessLookupError):
                os.killpg(proc.pid, signal.SIGKILL)
                require(not exited, 'child processes remained after exit')


def run(root, env, name, command, timeout, *, umask=-1):
    with child(root, env, command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, umask=umask) as proc:
        try:
            code = proc.wait(timeout=timeout)
        except subprocess.TimeoutExpired:
            raise SystemExit(f'{name} timed out')
        require(code == 0, f'{name} failed (exit {code})')
        print(name, 'ok', flush=True)


def receive(master, proc, stage, marker=None, timeout=10):
    deadline = time.monotonic() + timeout
    data = bytearray()
    while time.monotonic() < deadline:
        if select.select([master], [], [], 0.05)[0]:
            chunk = os.read(master, 65536)
            if b'\x1b[6n' in data[-3:] + chunk:
                os.write(master, b'\x1b[1;1R')
            data.extend(chunk)
            if marker and marker in data and b'\x1b[?2026l' in data[data.index(marker):]:
                return data
            if chunk:
                continue
        if proc.poll() is not None:
            require(not marker, f'{stage} exited early (exit {proc.returncode})')
            return data
    raise SystemExit(f'{stage} timed out')


def terminal(root, env, dsh, sig=None, error=None, disconnect=False):
    if not error:
        # A closed PTY cannot carry the launcher's exit marker.
        probe = root / 'node-exit.cjs'
        probe.write_text("const { writeFileSync } = require('node:fs')\n"
                         "if (require('node:worker_threads').isMainThread) process.once('exit', code =>\n"
                         "  writeFileSync(`${__dirname}/node-exit-${process.pid}-${code}`, ''))\n")
        env = dict(env, NODE_OPTIONS=f'--require="{probe}"')
    master, slave = pty.openpty()
    try:
        termios.tcsetwinsize(slave, (42, 126))
        original = termios.tcgetattr(master)
        with child(root, env, [dsh, '--profile', PROFILE], stdin=slave, stdout=slave,
                   preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0)) as proc:
            if error:
                output = receive(master, proc, error, timeout=20)
                require(proc.returncode > 0 and error.encode() in output and b'Reinstall @dsh-build/tui@' in output
                        and os.fsencode(root) not in output and termios.tcgetattr(master) == original
                        and not any((root / 'dsh/sessions').rglob('session*')),
                        'unexpected loader failure')
                print(error, 'exit', proc.returncode)
                return

            prompt = b'Type a message'
            startup = receive(master, proc, 'startup', prompt, timeout=30)
            require(not termios.tcgetattr(master)[3] & (termios.ECHO | termios.ICANON), 'terminal not raw')
            expected = 130 if sig == signal.SIGINT else 0
            marker = root / f'node-exit-{proc.pid}-{expected}'
            if sig:
                proc.send_signal(sig)
            else:
                os.write(master, b'/display\r')
                receive(master, proc, '/display', b'Message display')
                os.write(master, b'\x1b')
                receive(master, proc, 'Esc', prompt)
                if disconnect:
                    os.close(master)
                    master = None
                    code = proc.wait(timeout=10)
                    print('PTY hangup', 'exit', code, 'node-exit', marker.is_file(), flush=True)
                    require(code == 0 and marker.is_file(), 'PTY hangup failed')
                    return
                os.write(master, b'/quit\r')
            name = sig.name if sig else '/display Esc /quit'
            output = receive(master, proc, name)
            restored = termios.tcgetattr(master) == original
            reset = output.count(b'\x1b[<1u') == startup.count(b'\x1b[>3u') > 0 and all(
                output.rfind(b'\x1b[?' + mode + b'l') > output.rfind(b'\x1b[?' + mode + b'h')
                for mode in (b'2004', b'1004', b'1006', b'1015', b'1003', b'1002', b'1000', b'1049'))
            reset = reset and output.rfind(b'\x1b[?25h') > output.rfind(b'\x1b[?25l')
            node_exit = marker.is_file()
            ended = output.count(b'Session ended') == 1
            print(name, 'exit', proc.returncode, 'termios', restored, 'reset', reset,
                  'node-exit', node_exit, 'session-ended', ended, flush=True)
            require(restored and reset and node_exit and ended and proc.returncode == expected,
                    'terminal exit failed')
    finally:
        if master is not None:
            os.close(master)
        os.close(slave)


def smoke(args, root):
    archive = args.tgz.resolve(strict=True)
    data = archive.read_bytes()
    require(hashlib.sha256(data).hexdigest() == args.expected_sha256, 'archive SHA-256 mismatch')
    if args.expected_integrity is not None:
        integrity = 'sha512-' + base64.b64encode(hashlib.sha512(data).digest()).decode()
        require(integrity == args.expected_integrity, 'archive integrity mismatch')

    dsh = args.dsh_bin.absolute()
    env = environment(root, dsh)
    run(root, env, 'plugin install', [dsh, 'plugin', '--profile', PROFILE, 'add', '--save-exact', archive], 180)
    profile = Path('dsh/profiles') / PROFILE
    plugin = profile / 'node_modules/@dsh-build/tui'
    keys = shipping_targets(json.loads((root / plugin / 'package.json').read_bytes()))
    installed = {p.name for p in (root / plugin / 'native').glob('*.node')}
    require(args.target_key in keys and installed == {Path(binding_path(k)).name for k in keys}, 'wrong bindings')
    relative = plugin / binding_path(args.target_key)
    path = root / relative
    require(path.resolve() == path and hashlib.sha256(path.read_bytes()).hexdigest() == args.node_sha256,
            'installed native binding mismatch')
    run(root, env, 'shared exports (25 modules, 36 references) and compatibility',
        ['node', '--experimental-import-meta-resolve', '--input-type=module', '-e', SHARED_EXPORTS,
         dsh.resolve(), root / plugin / 'lib/index.js', PROFILE], 30)
    run(root, env, 'release API', ['node', '-e', API, path, args.target_key], 15)

    for sig in (None, signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        terminal(root, env, dsh, sig)
    terminal(root, env, dsh, disconnect=True)
    modes = Path(__file__).with_name('test-installed-file-modes.mjs').resolve()
    for mask, expected in ((0o022, '0644'), (0o077, '0600'), (0o027, '0640')):
        copy = root / f'permissions-{mask:03o}'
        isolated = environment(copy, dsh)
        shutil.copytree(root / profile, copy / profile, symlinks=True)
        run(copy, isolated, f'file creation umask {mask:03o} → {expected}',
            ['node', '--experimental-import-meta-resolve', modes, dsh.resolve(), PROFILE, expected], 45, umask=mask)
    for code in ('E_NATIVE_MISSING', 'E_NATIVE_DLOPEN'):
        copy = root / code
        isolated = environment(copy, dsh)
        shutil.copytree(root / profile, copy / profile, symlinks=True)
        broken = copy / relative
        require(broken.resolve() == broken and not broken.samefile(path), 'unsafe native copy')
        if code == 'E_NATIVE_MISSING':
            broken.unlink()
        else:
            target = TARGETS[args.target_key]
            other = next(t for t in TARGETS.values() if t.format == target.format and t.cpu != target.cpu)
            offset, size = (4, 4) if target.format == 'Mach-O' else (18, 2)
            with broken.open('r+b') as file:
                file.seek(offset)
                file.write(other.cpu.to_bytes(size, 'little'))
        terminal(copy, isolated, dsh, error=f'{code} ({args.target_key})')


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--tgz', type=Path, required=True)
    parser.add_argument('--expected-sha256', required=True)
    parser.add_argument('--expected-integrity')
    parser.add_argument('--target-key', choices=TARGETS, required=True)
    parser.add_argument('--node-sha256', required=True)
    parser.add_argument('--dsh-bin', type=Path,
                        default=Path(__file__).resolve().parents[1] / 'scripts/host/node_modules/.bin/dsh')
    try:
        with tempfile.TemporaryDirectory(prefix='mp-smoke-') as tmp:
            smoke(parser.parse_args(), Path(tmp).resolve())
    except (OSError, subprocess.SubprocessError, ValueError, KeyError, termios.error) as exc:
        raise SystemExit(f'installed package check failed ({type(exc).__name__})')
