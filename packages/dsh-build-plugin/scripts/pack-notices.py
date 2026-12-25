"""Prepare the notices that accompany the signed macOS binding in npm pack."""
import json
from pathlib import Path
import re
import shutil
import subprocess

plugin = Path(__file__).resolve().parents[1]
root = plugin.parents[1]
crate = root / 'crates/dsh-build-tui'
native = plugin / 'native'
binding = native / 'dsh_build_tui.darwin-arm64.node'
target = 'aarch64-apple-darwin'


def output(*args):
    return subprocess.check_output(args, cwd=crate, text=True).strip()


if output('lipo', '-archs', binding) != 'arm64':
    raise SystemExit(f'Expected an arm64 binding at {binding}')
subprocess.run(['codesign', '--verify', '--strict', binding], check=True)

# Cargo metadata locates crate sources; cargo tree excludes unused optional and
# development dependencies from the target's release graph.
toolchain = ['mise', 'exec', '--']
tree = output(*toolchain, 'cargo', 'tree', '--locked', '--target', target, '-e', 'normal,build',
              '--prefix', 'none', '--format', '{p}')
selected = {tuple(line.split()[:2]) for line in tree.splitlines()}
metadata = json.loads(output(*toolchain, 'cargo', 'metadata', '--locked', '--filter-platform', target,
                             '--format-version', '1'))
notice_name = re.compile(r'^(licen[cs]e|copying|copyright|unlicense|notice)([-._]|$)', re.I)
texts = {}
for package in metadata['packages']:
    name, version = package['name'], package['version']
    if (name, f'v{version}') not in selected or package['source'] is None:
        continue  # The project and its three vendored crates are in THIRD_PARTY_LICENSES.txt.
    directory = Path(package['manifest_path']).parent
    files = {p for p in directory.rglob('*') if notice_name.match(p.name) and p.is_file()}
    if package['license_file']:
        files.add(directory / package['license_file'])
    # These crates publish their shared repository license outside the crate.
    if not files and package['repository'] == 'https://github.com/napi-rs/napi-rs':
        files.add(crate / 'licenses/LICENSE-napi-rs')
    if not files and name == 'tui-scrollbar':
        files.add(crate / 'licenses/LICENSE-tui-scrollbar')
    if not files:
        raise SystemExit(f'Missing license text for {name} {version}')
    for path in sorted(files):
        label = path.relative_to(directory) if path.is_relative_to(directory) else path.name
        texts.setdefault(path.read_text().strip(), []).append(f'{name} {version} / {label}')

with (native / 'CARGO_LICENSES.txt').open('w') as notices:
    for text, sources in texts.items():
        notices.write('\n'.join(sources) + '\n\n' + text + '\n\n')
sysroot = Path(output(*toolchain, 'rustc', '--print', 'sysroot'))
shutil.copyfile(sysroot / 'share/doc/rust/COPYRIGHT-library.html', native / 'COPYRIGHT-library.html')
for name in ('LICENSE', 'NOTICE'):
    shutil.copyfile(root / name, plugin / name)

for path in [plugin / name for name in ('LICENSE', 'NOTICE', 'README.md', 'package.json',
                                      'agent-presets.patch.yml', 'cordis.patch.yml')] + [
        native / 'CARGO_LICENSES.txt', native / 'COPYRIGHT-library.html', binding,
        *(plugin / 'lib').rglob('*')]:
    if path.is_symlink():
        raise SystemExit('Refusing linked package content')
    if path.is_file():
        path.chmod(0o755 if path == binding else 0o644)
