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


def run(root, env, name, command, timeout):
    with child(root, env, command, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL) as proc:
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
    run(root, env, 'release API', ['node', '-e', API, path, args.target_key], 15)

    for sig in (None, signal.SIGTERM, signal.SIGINT, signal.SIGHUP):
        terminal(root, env, dsh, sig)
    terminal(root, env, dsh, disconnect=True)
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
