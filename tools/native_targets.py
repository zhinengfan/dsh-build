"""Supported native builds and the subset shipped by the plugin."""
import re
import sys
from typing import NamedTuple


class Target(NamedTuple):
    triple: str
    format: str
    cpu: int
    runner: str
    minimum: str


TARGETS = {
    'darwin-arm64': Target('aarch64-apple-darwin', 'Mach-O', 0x0100000C, 'macos-15', '11.0'),
    'darwin-x64': Target('x86_64-apple-darwin', 'Mach-O', 0x01000007, 'macos-26-intel', '13.5'),
    'linux-x64-gnu': Target('x86_64-unknown-linux-gnu', 'ELF64 LE', 62, 'ubuntu-24.04', '2.36'),
    'linux-arm64-gnu': Target('aarch64-unknown-linux-gnu', 'ELF64 LE', 183, 'ubuntu-24.04-arm', '2.36'),
}


def binding_path(key):
    return f'native/dsh_build_tui.{key}.node'


def shipping_targets(package):
    files = package.get('files')
    if not isinstance(files, list) or not all(isinstance(path, str) for path in files):
        raise ValueError('Expected a package files list')
    bindings = {binding_path(key): key for key in TARGETS}
    keys = []
    for path in files:
        if path in bindings:
            keys.append(bindings[path])
        elif path not in ('native/CARGO_LICENSES.txt', 'native/COPYRIGHT-library.html'):
            first = path.split('/', 1)[0]
            if (not re.fullmatch(r'[\w-][\w.-]*', first) or first.lower() == 'native'
                    or '..' in path.split('/') or path.endswith('.node')):
                raise ValueError(f'Unexpected package path: {path}')
    if not keys or len(set(keys)) != len(keys):
        raise ValueError('Expected distinct native bindings')
    for index, field in enumerate(('os', 'cpu')):
        if package.get(field) != list(dict.fromkeys(key.split('-')[index] for key in keys)):
            raise ValueError(f'Native bindings disagree with {field}')
    bundle = package.get('dsh', {}).get('bundle', {})
    if bundle.get('platforms', package['os']) != package['os']:
        raise ValueError('Bundle platforms disagree with os')
    return keys


if __name__ == '__main__':
    if len(sys.argv) != 2 or sys.argv[1] not in TARGETS:
        raise SystemExit('Expected a supported native target key')
    target = TARGETS[sys.argv[1]]
    print(target.triple, target.minimum)
