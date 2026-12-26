"""Check native build records and pack the bindings selected by package.json."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import runpy
import shutil
import subprocess
import sys

from native_targets import TARGETS, binding_path, shipping_targets

check = runpy.run_path(str(Path(__file__).with_name('repo-check.py')))
require = check['require']
read = check['local_bytes']
plugin = Path(check['PLUGIN'])


def distinct(pairs):
    obj = dict(pairs)
    require(len(obj) == len(pairs), 'duplicate-field')
    return obj


def provenance():
    def output(*args):
        return subprocess.check_output(args, text=True).strip()

    head = output('git', 'rev-parse', 'HEAD')
    require(head == os.environ['GITHUB_SHA'], 'changed-head')
    require(not output('git', 'status', '--porcelain=v1', '--untracked-files=all'), 'dirty-tree')
    tools = {cmd: output(cmd, '--version') for cmd in ('node', 'npm', 'pnpm', 'dsh', 'rustc', 'cargo')}
    tools.update(python=platform.python_version(), mise=output('mise', '--version').split()[0])
    return dict(commit=head, run_id=os.environ['GITHUB_RUN_ID'], tools=tools)


def describe(path, data):
    return dict(name=path.name, bytes=len(data), sha256=hashlib.sha256(data).hexdigest())


def binding(directory, key, source):
    path = directory / Path(binding_path(key)).name
    data = read(path)
    graph = read(directory / f'{key}.json')
    record = dict(target=key, **describe(path, data), graph_sha256=hashlib.sha256(graph).hexdigest())
    info = json.loads(graph, object_pairs_hook=distinct)
    require(info['target'] == key and info['sha256'] == record['sha256']
            and info['rustc'] == source['tools']['rustc'] and info['packages'], 'wrong-graph')
    return record


def record_build(directory, key, source):
    record = binding(directory, key, source)
    path = directory / record['name']
    check['native'](read(path), key, record['sha256'])
    if TARGETS[key].format == 'Mach-O':
        signature = subprocess.check_output(['codesign', '-dv', '--verbose=4', path],
                                            stderr=subprocess.STDOUT, text=True)
        record['CDHash'] = next(line[7:] for line in signature.splitlines() if line.startswith('CDHash='))
    (directory / 'build.json').write_text(json.dumps(source | record, indent=2) + '\n')


def collect(directory, keys, source):
    require(keys and set(keys) <= TARGETS.keys() and len(keys) == len(set(keys)), 'invalid-targets')
    require({p.name for p in directory.iterdir()} == {'native-' + k for k in keys}, 'artifact-set')
    records = {}
    for key in keys:
        folder = directory / ('native-' + key)
        files = {'build.json', f'{key}.json', Path(binding_path(key)).name}
        require({p.name for p in folder.iterdir()} == files, 'artifact-files')
        meta = json.loads(read(folder / 'build.json'), object_pairs_hook=distinct)
        record = binding(folder, key, source)
        if TARGETS[key].format == 'Mach-O':
            require(re.fullmatch('[a-f0-9]{40}', meta.get('CDHash', '')), 'invalid-cdhash')
            record['CDHash'] = meta['CDHash']
        require(meta == source | record, 'wrong-build')
        records[key] = record
    return records


def pack(directory, destination, source):
    keys = shipping_targets(json.loads((plugin / 'package.json').read_bytes()))
    matrix = json.loads(os.environ['BUILD_MATRIX'], object_pairs_hook=distinct)
    builds = collect(directory, [row['key'] for row in matrix], source)
    require(set(keys) <= builds.keys(), 'missing-binding')
    native = plugin / 'native'
    require(not native.is_symlink() and not any(native.glob('*.node')), 'stale-binding')
    graphs = directory.parent / 'graphs'
    graphs.mkdir()
    destination.mkdir()
    digests = []
    for key in keys:
        folder = directory / ('native-' + key)
        path = plugin / binding_path(key)
        shutil.copyfile(folder / path.name, path)
        path.chmod(0o755)
        shutil.copyfile(folder / f'{key}.json', graphs / f'{key}.json')
        digests.extend(['--node-sha256', key + '=' + builds[key]['sha256']])

    subprocess.run(['pnpm', 'pack', '--pack-destination', destination], cwd=plugin, check=True,
                   env={**os.environ, 'DSH_NATIVE_GRAPHS': str(graphs)})
    tgz, = destination.glob('*.tgz')
    subprocess.run([sys.executable, '-B', 'tools/repo-check.py', '--tgz', tgz, *digests], check=True)
    data = read(tgz)
    package = describe(tgz, data)
    package['integrity'] = 'sha512-' + base64.b64encode(hashlib.sha512(data).digest()).decode()
    manifest = dict(source, bindings={k: builds[k] for k in keys}, tgz=package)
    summary = destination / 'manifest.json'
    summary.write_text(json.dumps(manifest, indent=2) + '\n')
    (destination / 'SHA256SUMS').write_text(
        f"{package['sha256']}  {tgz.name}\n{hashlib.sha256(read(summary)).hexdigest()}  {summary.name}\n")
    smoke = [dict(key=k, runner=TARGETS[k].runner, sha256=builds[k]['sha256']) for k in keys]
    with open(os.environ['GITHUB_OUTPUT'], 'a') as outputs:
        print('smoke=' + json.dumps(smoke), 'sha256=' + package['sha256'],
              'integrity=' + package['integrity'], sep='\n', file=outputs)


if __name__ == '__main__':
    parser = argparse.ArgumentParser()
    parser.add_argument('directory', type=Path)
    command = parser.add_mutually_exclusive_group(required=True)
    command.add_argument('--record', choices=TARGETS)
    command.add_argument('--pack', type=Path)
    args = parser.parse_args()
    if args.record:
        record_build(args.directory, args.record, provenance())
    else:
        pack(args.directory.absolute(), args.pack.absolute(), provenance())
