import gzip
import hashlib
import io
import json
from pathlib import Path
import runpy
import struct
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

from native_targets import TARGETS, binding_path, shipping_targets

CHECK = Path(__file__).resolve().with_name('repo-check.py')
gate = runpy.run_path(str(CHECK))
CRATE = gate['CRATE']
pack = runpy.run_path(str(CHECK.parents[1] / gate['PLUGIN'] / 'scripts/pack-notices.py'))


def package(data=b'good', name='package/a', **overrides):
    buf = io.BytesIO()
    with gzip.GzipFile(fileobj=buf, mode='wb', compresslevel=6, mtime=0) as zipped:
        with tarfile.open(fileobj=zipped, mode='w') as tar:
            item = tarfile.TarInfo(name)
            item.mtime = gate['EPOCH']
            item.size = len(data)
            for key, value in overrides.items():
                setattr(item, key, value)
            tar.addfile(item, io.BytesIO(data))
    return buf.getvalue()


class Check(unittest.TestCase):
    def test_commit_and_dirty_tree(self):
        with tempfile.TemporaryDirectory() as tmp:
            def git(*args):
                subprocess.run(['git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture.invalid',
                                *args], cwd=tmp, check=True, capture_output=True)

            def check(expected, code=1):
                result = subprocess.run([sys.executable, '-B', str(CHECK)], cwd=tmp, capture_output=True)
                self.assertEqual(result.returncode, code)
                self.assertTrue(expected in result.stdout)
                self.assertFalse(secret in result.stdout + result.stderr)

            git('init', '-q')
            path = Path(tmp) / 'a.ts'
            secret = b'sk-' + b'x' * 24
            path.write_bytes(secret)
            git('add', '.')
            git('commit', '-qm', 'fixture')
            check(b'secret')
            path.write_bytes(b'')
            check(b'secret')
            git('add', '.')
            check(b'dirty-tree')
            git('commit', '-qm', 'clean')
            check(b'checked', 0)
            path.write_bytes(b'// Owner')
            check(b'dirty-tree')
            git('commit', '-qam', 'process')
            check(b'process-comments')

    def test_product_terms_and_literals(self):
        files = {
            'code.rs': r'''let paste = "l1\nl2 // Owner"; // f64 owner s1 s4 a 24 A 1
let raw = r#"// S1"#; // DELTA-D05 openai-codex d71f6e0
let route = "https://example.invalid"; // 批次、交接、复核、计划评审
'''.encode(),
            'code.ts': b'''const a = '// S2'; const b = `/* W3 */`; // jobOwner''',
            'config.yaml': b'prompt: |\n  # Owner\nkey: "# S1"',
            'notes.md': '批次与交接，计划评审，人工复核。'.encode(),
            'code.py': b's = "# Owner"',
            'script.sh': b'echo "# Owner"',
        }
        self.assertFalse(gate['process_lines'](files))

    def test_process_comments(self):
        cases = [
            ('a.ts', 'run();// 批 2'), ('a.rs', 'run();//codex 评审'),
            ('a.ts', 'call(/* J06-PRE-04 */ true)'),
            ('a.rs', '/* text\n W4 */'), ('a.py', 'x = 1# S1'),
            ('a.py', '"""Owner 决定"""'), ('a.sh', 'echo x # P1'),
            ('cordis.patch.yml', 'key: true # 2026-10-04: change'),
            ('a.yaml', 'key: "ok"# J01-KEY-01'),
            ('a.md', 'Owner 决定'), ('a.md', '.artifacts/orchestration/fixture'),
            ('a.ts', 'const s = "//"; // zcode'), ('a.rs', '// DELTA-D08'),
            (CRATE + 'src/terminal/backend.rs', '// review'),
            (CRATE + 'tests/terminal_provenance.rs', '// S4'),
        ]
        for i, (name, content) in enumerate(cases):
            with self.subTest(i=i):
                self.assertTrue(gate['process_lines']({name: content.encode()}))

    def test_provenance_matches_only_exact_bytes(self):
        for name in gate['TERMINAL_PROVENANCE']:
            data = (CHECK.parents[1] / name).read_bytes()
            self.assertFalse(gate['process_lines']({name: data}))
            self.assertTrue(gate['process_lines']({name: data + b'\n'}))

    def test_sensitive(self):
        tail = 'x' * 20
        cases = ['Cookie: ' + tail + '=aaa', 'Authorization: ' + 'Basic ' + tail,
                 'Authorization: ' + 'OAuth ' + tail, 'ya29.' + tail,
                 'AKIA' + 'X' * 16, 'ASIA' + 'X' * 16, 'AIza' + 'x' * 35,
                 'sk_live_' + tail, 'eyJ' + tail + '.' + tail + '.' + tail,
                 'sk-' + tail[:8] + '\n' + tail[8:], 'sk-' + tail[:8] + '%2F' + tail[8:],
                 'sk-' + tail[:8] + '" + "' + tail[8:], 'https://fixture:' + tail + '@example.invalid',
                 '/{}/fixture'.format('Users'), '/{}/fixture'.format('Volumes'), 'task_' + 'a' * 12,
                 'ctx_' + 'b' * 12, 'dispatch:' + tail, 'fixture' + '@fixture.invalid',
                 '.' + 'agents/' + tail, '{}_API_KEY'.format('AGNES'), 'apihub.{}'.format('agnes-ai.com'),
                 ''.join(chr(i) for i in range(65, 91)) + '0123456789abcdef']
        cases.append('EXAMPLE_TOKEN=' + tail)
        for i, case in enumerate(cases):
            with self.subTest(i=i):
                self.assertTrue(list(gate['sensitive'](case, 'a.ts')))

    def test_metadata(self):
        def rejects(files, rule):
            self.assertIn(rule, [r for _, r in gate['metadata'](files)])

        rejects({'package.json': b'{"scripts":{"postinstall":"run"}}'}, 'install-hook')
        rejects({'package.json': b'{"repository":"deepseek-ai/dsh-build"}'}, 'repository')
        rejects({'Cargo.toml': b'repository = "https://github.com/deepseek-ai/dsh-build"'}, 'repository')
        rejects({'NOTICE': b'crates/dsh-build-tui/src/gone.rs'}, 'notice-path')
        rejects({CRATE + 'Cargo.lock': b'name = "ratatui"\nversion = "0.30.2"',
                 CRATE + 'licenses/NOTICE-xai-ratatui-inline': b'Ratatui 0.29.0'}, 'terminal-version')
        self.assertEqual(list(gate['links']({'a.md': b'[a](b.md) [b](#missing)'})),
                         [('a.md', 'broken-link'), ('a.md', 'broken-anchor')])

    def test_crate_publish(self):
        def rules(data):
            return [rule for _, rule in gate['metadata']({CRATE + 'Cargo.toml': data})]

        self.assertNotIn('publishable-crate', rules(b'[package]\npublish = false # local only'))
        for data in (b'[package]\npublish = true\n[package.metadata]\npublish = false',
                     b'[package.metadata]\npublish = false', b'[package]\npublish = 0'):
            self.assertIn('publishable-crate', rules(data))

    def test_public_package(self):
        path = gate['PLUGIN'] + 'package.json'
        plugin = json.loads((CHECK.parents[1] / path).read_bytes())

        def rules(manifest, name=path):
            return [rule for _, rule in gate['metadata']({name: json.dumps(manifest).encode()})]

        self.assertEqual(rules(plugin), [])
        self.assertEqual(rules({**plugin, 'version': '1.2.3-rc.0+build.1'}), [])
        for name in ('scripts/host/package.json', gate['PLUGIN'] + 'lib/nested/package.json',
                     'third_party/example/package.json'):
            self.assertIn('public-package', rules({}, name))
            self.assertIn('public-package', rules({'private': 1}, name))
            self.assertEqual(rules({'private': True}, name), [])
        for value in (True, False, None, 0):
            self.assertIn('public-package', rules({**plugin, 'private': value}))
        for key, value in [('name', 'other'), ('os', ['linux']), ('cpu', ['arm64', 'x64']),
                           ('homepage', 'https://example.org'), ('bugs', {'url': 'https://example.org'}),
                           ('license', 'MIT'), ('engines', {'node': '>=24'}),
                           ('keywords', []), ('keywords', [' ']), ('keywords', 'dsh'),
                           ('version', ''), ('version', 1), ('version', '1.2'), ('version', '1.2.3-01'),
                           ('repository', {**plugin['repository'], 'extra': True}),
                           ('publishConfig', {**plugin['publishConfig'], 'tag': 'latest'}),
                           ('repository', {**plugin['repository'], 'directory': 'other'}),
                           ('repository', {**plugin['repository'], 'url': 'https://example.org'}),
                           ('publishConfig', {**plugin['publishConfig'], 'access': 'restricted'}),
                           ('publishConfig', {**plugin['publishConfig'], 'registry': 'https://example.org'})]:
            with self.subTest(key=key, value=value):
                self.assertIn('public-package', rules({**plugin, key: value}))
                self.assertIn('public-package', rules({k: v for k, v in plugin.items() if k != key}))
        for hook in ('preinstall', 'install', 'postinstall', 'prepare', 'prepublish', 'prepublishOnly',
                     'publish', 'postpublish', 'prepack', 'postpack', 'pnpm:preinstall', 'pnpm:devPreinstall'):
            with self.subTest(hook=hook):
                self.assertIn('install-hook', rules({**plugin, 'scripts': {hook: 'run'}}))

    def test_native_targets(self):
        self.assertEqual(TARGETS, {
            'darwin-arm64': ('aarch64-apple-darwin', 'Mach-O', 0x0100000C, 'macos-15', '11.0'),
            'darwin-x64': ('x86_64-apple-darwin', 'Mach-O', 0x01000007, 'macos-26-intel', '13.5'),
            'linux-x64-gnu': ('x86_64-unknown-linux-gnu', 'ELF64 LE', 62, 'ubuntu-24.04', '2.36'),
            'linux-arm64-gnu': ('aarch64-unknown-linux-gnu', 'ELF64 LE', 183, 'ubuntu-24.04-arm', '2.36'),
        })
        files = [binding_path(key) for key in TARGETS]
        manifest = dict(files=files, os=['darwin', 'linux'], cpu=['arm64', 'x64'])
        self.assertEqual(shipping_targets(manifest), list(TARGETS))
        single = dict(files=['lib/**/*.js', 'native/dsh_build_tui.linux-x64-gnu.node'],
                      os=['linux'], cpu=['x64'], dsh={'bundle': {'platforms': ['linux']}})
        self.assertEqual(shipping_targets(single), ['linux-x64-gnu'])
        for bad in [[], files * 2, files + [binding_path('linux-arm64')], files + ['native'],
                    files + ['native/*.node'], files + ['**/*'], files + ['native/dsh_build_tui.*.node']]:
            with self.subTest(files=bad), self.assertRaises(ValueError):
                shipping_targets({**manifest, 'files': bad})
        for bad in [dict(os=['darwin']), dict(cpu=['x64']), dict(cpu=['arm64', 'x64', 'x64']),
                    dict(os=['darwin', 'linux', 'linux']), dict(dsh={'bundle': {'platforms': ['linux']}})]:
            with self.subTest(**bad), self.assertRaises(ValueError):
                shipping_targets({**manifest, **bad})

    def test_cargo_notices(self):
        with tempfile.TemporaryDirectory() as tmp:
            def dependency(source, name, version, text):
                directory = Path(tmp) / source / name / version
                directory.mkdir(parents=True)
                if text:
                    (directory / 'LICENSE').write_text(text)
                return dict(name=name, version=version, source=source, repository=None,
                            manifest_path=str(directory / 'Cargo.toml'), license_file=None)

            a = dependency('one', 'a', '1', 'Shared')
            b = dependency('two', 'b', '1', 'Shared')
            newer = dependency('one', 'a', '2', 'New')
            fork = dependency('two', 'a', '1', 'Fork')
            extra = dependency('copy', 'b', '1', 'Shared')
            extra['source'] = b['source']
            (Path(extra['manifest_path']).parent / 'NOTICE').write_text('Other')
            graphs = [[b, a], [newer, extra, a, fork]]
            expected = ('a 1 / LICENSE\nb 1 / LICENSE\n\nShared\n\n'
                        'a 1 / LICENSE\n\nFork\n\na 2 / LICENSE\n\nNew\n\nb 1 / NOTICE\n\nOther\n\n')
            self.assertEqual(pack['cargo_notices'](graphs), expected)
            self.assertEqual(pack['cargo_notices'](reversed(graphs)), expected)
            (Path(extra['manifest_path']).parent / 'LICENSE').write_text('Conflict')
            with self.assertRaises(ValueError):
                pack['cargo_notices'](graphs)
            missing = dependency('one', 'c', '1', '')
            with self.assertRaises(ValueError):
                pack['cargo_notices']([[a], [missing]])
            (Path(missing['manifest_path']).parent / 'LICENSE').symlink_to(Path(a['manifest_path']).parent / 'LICENSE')
            with self.assertRaises(ValueError):
                pack['cargo_notices']([[missing]])

    def test_native_package_graphs(self):
        graphs = pack['package_graphs']
        with self.assertRaises(ValueError):
            list(graphs(['darwin-arm64', 'linux-x64-gnu'], None))
        key = 'linux-x64-gnu'
        packages = [dict(source='registry', name='a', version='1')]
        with tempfile.TemporaryDirectory() as tmp, patch.dict(
                graphs.__globals__, plugin=Path(tmp), cargo_packages=lambda _: packages, output=lambda *_: 'rustc'):
            binding = Path(tmp) / binding_path(key)
            binding.parent.mkdir()
            binding.write_bytes(b'node')
            saved = Path(tmp) / f'{key}.json'
            saved.write_text(json.dumps(pack['graph'](key, packages, binding)))
            self.assertEqual(list(graphs([key], tmp)), [packages])
            packages[0]['source'] = 'git'
            with self.assertRaises(ValueError):
                list(graphs([key], tmp))
            packages[0]['source'] = 'registry'
            binding.write_bytes(b'other')
            with self.assertRaises(ValueError):
                list(graphs([key], tmp))

    def test_source(self):
        def rules(code):
            return list(gate['source_rules']('src/config/a.ts', code, ''))

        self.assertIn('unregistered-revision', rules('// upstream ' + 'deadbee'))
        for directive in ['@ts-' + 'nocheck', 'eslint-' + 'disable']:
            self.assertIn('file-exemption', rules('// ' + directive))
        write = 'writeFileSync(realpathSync(file), data)'
        self.assertIn('unsafe-workspace-write', rules(write))
        self.assertTrue(rules(write + ' // repo-check: allow 2000-01-01 expired'))
        self.assertTrue(rules(write + ' // repo-check: allow 2999-12-31'))
        self.assertFalse(rules(write + ' // repo-check: allow 2999-12-31 fixture'))
        for env in ['process.env', '{ ...process.env }']:
            self.assertIn('inherited-environment', rules('spawn(cmd, {env: ' + env + '})'))

    def test_archive(self):
        expected = {'package/a': b'good'}
        blob = package()
        gate['archive'](blob, expected)
        for changes in [dict(uid=501), dict(gid=501), dict(uname='fixture'), dict(gname='fixture'),
                        dict(mtime=0), dict(mode=0o755), dict(type=tarfile.SYMTYPE),
                        dict(pax_headers={'comment': 'fixture'}), dict(data=b'evil'),
                        dict(data=b'more data'), dict(name='../a'), dict(name='package/extra'),
                        dict(mode=0o600)]:
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                gate['archive'](package(**changes), expected)
        for name in ('package/node_modules/a', 'package/lib/node_modules/a.js'):
            with self.assertRaisesRegex(ValueError, '^tar-node-modules$'):
                gate['archive'](package(name=name), {name: b'good'})
        for bad in [blob[:4] + b'\x01' + blob[5:], blob + blob, blob[:-1]]:
            with self.assertRaises(ValueError):
                gate['archive'](bad, expected)
        with self.assertRaises(ValueError):
            gate['archive'](blob, {**expected, 'package/b': b''})
        with self.assertRaises(ValueError):
            gate['archive'](package(name='package/' + gate['NODE']), {'package/' + gate['NODE']: b'good'})

    def test_size_limit(self):
        with patch.dict(gate['archive'].__globals__, LIMIT=8192):
            data = b'0' * 8193
            with self.assertRaisesRegex(ValueError, 'tar-size'):
                gate['archive'](package(data), {'package/a': data})

    def test_linked_parent(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            (root / 'real').mkdir()
            (root / 'real/a').write_bytes(b'a')
            (root / 'alias').symlink_to(root / 'real')
            with self.assertRaises(ValueError):
                gate['local_bytes'](root / 'alias/a')

    def test_binding(self):
        header = struct.pack('<8I', 0xfeedfacf, 0x100000c, 0, 6, 2, 144, 0, 0)
        with self.assertRaises(ValueError):
            gate['native'](header[:8])
        data = header + b''.join(struct.pack('<II16s16xQQ16x', 25, 72, name, 0, 32)
                                for name in [b'__TEXT', b'__LINKEDIT']) + b'napi_register_module_v1'
        gate['native'](data, hashlib.sha256(data).hexdigest())
        with self.assertRaises(ValueError):
            gate['native'](data, '0' * 64)


if __name__ == '__main__':
    unittest.main()
