"""Collect the release dependency notices for the bindings listed in package.json."""
import argparse
from collections import Counter
import hashlib
from itertools import chain
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

plugin = Path(__file__).resolve().parents[1]
root = plugin.parents[1]
crate = root / 'crates/dsh-build-tui'
native = plugin / 'native'
sys.path.insert(0, str(root / 'tools'))
from native_targets import TARGETS, binding_path, shipping_targets


def output(*args):
    return subprocess.check_output(args, cwd=crate, text=True).strip()


def cargo_packages(key):
    target = TARGETS[key].triple
    tree = output('cargo', 'tree', '--locked', '--target', target, '-e', 'normal,build',
                  '--prefix', 'none', '--format', '{p}')
    lines = {line.removesuffix(' (*)') for line in tree.splitlines()}
    selected = Counter(tuple(line.split()[:2]) for line in lines)
    metadata = json.loads(output('cargo', 'metadata', '--locked', '--filter-platform', target,
                                 '--format-version', '1'))
    packages = [p for p in metadata['packages'] if (p['name'], 'v' + p['version']) in selected]
    if not selected or Counter((p['name'], 'v' + p['version']) for p in packages) != selected:
        raise ValueError(f'Incomplete or ambiguous Cargo metadata for {key}')
    return packages


def graph(key, packages, binding):
    return {
        'target': key,
        'rustc': output('rustc', '-V'),
        'sha256': hashlib.sha256(binding.read_bytes()).hexdigest(),
        'packages': sorted([[p['source'] or str(Path(p['manifest_path']).parent.relative_to(root)),
                             p['name'], p['version']] for p in packages]),
    }


notice_name = re.compile(r'^(licen[cs]e|copying|copyright|unlicense|notice)([-._]|$)', re.I)


def license_files(package):
    directory = Path(package['manifest_path']).parent
    files = {p for p in directory.rglob('*') if notice_name.match(p.name) and (p.is_file() or p.is_symlink())}
    if package['license_file']:
        files.add(directory / package['license_file'])
    # These crates publish their shared repository license outside the crate.
    if not files and package['repository'] == 'https://github.com/napi-rs/napi-rs':
        files.add(crate / 'licenses/LICENSE-napi-rs')
    if not files and package['name'] == 'tui-scrollbar':
        files.add(crate / 'licenses/LICENSE-tui-scrollbar')
    if not files:
        raise ValueError(f"Missing license text for {package['name']} {package['version']}")
    for path in files:
        if path.is_symlink() or not path.is_file():
            raise ValueError(f'Invalid license file: {path}')
        label = path.relative_to(directory) if path.is_relative_to(directory) else Path(path.name)
        yield label, path.read_text().strip()


def cargo_notices(graphs):
    licenses = {}
    for package in chain.from_iterable(graphs):
        if package['source'] is None:
            continue  # Local crates are covered by THIRD_PARTY_LICENSES.txt.
        for label, text in license_files(package):
            key = (package['name'], package['version'], package['source'], label)
            if not text or licenses.setdefault(key, text) != text:
                raise ValueError(f'Empty or conflicting license for {key}')
    texts = {}
    for (name, version, _, label), text in sorted(licenses.items()):
        texts.setdefault(text, []).append(f'{name} {version} / {label}')
    return ''.join('\n'.join(sources) + '\n\n' + text + '\n\n' for text, sources in texts.items())


def require_native(key):
    if key not in TARGETS or f'host: {TARGETS[key].triple}' not in output('rustc', '-vV').splitlines():
        raise ValueError(f'Collect the {key} package graph on its native host')


def package_graphs(keys, directory):
    if not directory:
        if len(keys) != 1:
            raise ValueError('Set DSH_NATIVE_GRAPHS to the directory of native package graphs')
        require_native(keys[0])
    for key in keys:
        packages = cargo_packages(key)
        if directory:
            saved = Path(directory) / f'{key}.json'
            binding = plugin / binding_path(key)
            if saved.parent.is_symlink() or saved.is_symlink():
                raise ValueError(f'Refusing linked package graph for {key}')
            if json.loads(saved.read_bytes()) != graph(key, packages, binding):
                raise ValueError(f'Native package graph mismatch for {key}')
        yield packages


def prepare(directory):
    manifest = plugin / 'package.json'
    lib = plugin / 'lib'
    if any(path.is_symlink() for path in (manifest, native, lib)):
        raise ValueError('Refusing linked package content')
    keys = shipping_targets(json.loads(manifest.read_bytes()))
    bindings = {plugin / binding_path(key) for key in keys}
    copies = {plugin / name: root / name for name in ('LICENSE', 'NOTICE')}
    sysroot = Path(output('rustc', '--print', 'sysroot'))
    copies[native / 'COPYRIGHT-library.html'] = sysroot / 'share/doc/rust/COPYRIGHT-library.html'
    licenses = native / 'CARGO_LICENSES.txt'
    files = {plugin / name for name in ('README.md', 'package.json', 'agent-presets.patch.yml',
                                       'cordis.patch.yml', 'lib/THIRD_PARTY_LICENSES.txt')}
    files.update(p for p in lib.rglob('*') if p.is_symlink() or not p.is_dir())
    if any(p.is_symlink() for p in [licenses, *bindings, *files, *copies, *copies.values()]):
        raise ValueError('Refusing linked package content')
    for path in [*bindings, *files, *copies.values()]:
        if not path.is_file() or not path.stat().st_size:
            raise ValueError(f'Missing package content: {path}')
    licenses.write_text(cargo_notices(package_graphs(keys, directory)))
    for dest, source in copies.items():
        shutil.copyfile(source, dest)
    for path in [*files, *copies, licenses, *bindings]:
        path.chmod(0o755 if path in bindings else 0o644)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('--graph', nargs=2, metavar=('KEY', 'BINDING'))
    args = parser.parse_args()
    if args.graph:
        key, binding = args.graph
        require_native(key)
        print(json.dumps(graph(key, cargo_packages(key), Path(binding))))
    else:
        prepare(os.environ.get('DSH_NATIVE_GRAPHS'))
