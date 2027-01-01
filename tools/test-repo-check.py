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
DARWIN_WORDS = 'providerThinkingfs.routedecisionexitCodechannels'
LINUX_WORDS = 'explicitquestionsc.other'
AUX_POOL = struct.pack('<d', 100.0) + b'explicitevidencequestionstoppingaux.editsc.other'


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


def macho(cpu, kind=6):
    header = struct.pack('<8I', 0xfeedfacf, cpu, 0, kind, 2, 144, 0, 0)
    return header + b''.join(struct.pack('<II16s16xQQ16x', 25, 72, name, 0, 32)
                             for name in [b'__TEXT', b'__LINKEDIT']) + b'_napi_register_module_v1'


def elf(cpu, kind=3):
    header = struct.pack('<16sHHIQQQI6H', b'\x7fELF\x02\x01\x01', kind, cpu, 1, 0, 64, 120, 0,
                         64, 56, 1, 64, 2, 1)
    return header + bytes(56 + 128) + b'napi_register_module_v1'


def literal_pools(value):
    number = struct.pack('<d', value).decode('ascii')
    return (
        number + DARWIN_WORDS + '  │',
        bytes.fromhex('30 03 01 00 4a 03 01 00').decode() + number + LINUX_WORDS + '\x1b[?2026h',
        number + DARWIN_WORDS + '   thinking',
        number + 'questionprovidertl.retryThinking',
    )


class Check(unittest.TestCase):
    def test_commit_and_dirty_tree(self):
        with tempfile.TemporaryDirectory() as tmp:
            def git(*args):
                subprocess.run(['git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture.invalid',
                                *args], cwd=tmp, check=True, capture_output=True)

            def check(expected, *args, code=1):
                result = subprocess.run([sys.executable, '-B', str(CHECK), *args], cwd=tmp, capture_output=True)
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
            check(b'checked', code=0)
            rejected = subprocess.run([sys.executable, '-B', str(CHECK), '--strict'], cwd=tmp, capture_output=True)
            self.assertEqual(rejected.returncode, 2)
            self.assertIn(b'--strict', rejected.stderr)
            check(b'missing-binding-digest', '--tgz', 'fixture.tgz')
            check(b'digest-without-package', '--node-sha256', 'darwin-arm64=' + 'a' * 64)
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
        binding = binding_path('linux-x64-gnu')
        for root in ('home/runner', 'home/builder', '__w', 'root/.cargo', 'root/.rustup', 'github/workspace'):
            with self.subTest(root=root):
                self.assertIn('private-reference', gate['sensitive'](f'/{root}/src/lib.rs', binding))
        self.assertIn('private-reference', gate['sensitive'](str(Path.cwd() / 'src/lib.rs'), binding))
        self.assertIn('secret', gate['sensitive']('sk-' + tail, binding))
        self.assertIn('license-contacts', gate['sensitive']('fixture', 'native/CARGO_LICENSES.txt'))

    def test_native_float_and_literals(self):
        for value in (13.5, 16.0, 50.0, 64.0, 100.0, 136.0, 200.0):
            for i, pool in enumerate(literal_pools(value)):
                for key in TARGETS:
                    with self.subTest(key=key, value=value, pool=i):
                        self.assertEqual(list(gate['sensitive'](pool, binding_path(key))), [])

    def test_native_literal_suffixes(self):
        # New translation keys can end in real top-level domains.
        suffixes = {word.split('.')[1] for word in gate['native_literals']() if '.' in word}
        self.assertLessEqual(suffixes, {'other', 'quote', 'retry', 'route'})

    def test_native_aux_edit(self):
        self.assertEqual(len(AUX_POOL), 56)
        self.assertNotIn('aux.edit', gate['native_literals']())
        pools = (AUX_POOL, b'\xff\xc3\xa9' + bytes(5) + AUX_POOL + b'\x1b[?2026h',
                 b'x' + struct.pack('<d', 50.0) + bytes(7) + AUX_POOL,
                 struct.pack('<d', 100.0) + b'provideraux.editsc.other')
        for key in TARGETS:
            binding = binding_path(key)
            for i, pool in enumerate(pools):
                with self.subTest(key=key, case=i):
                    self.assertEqual(list(gate['sensitive'](pool, binding)), [])

    def test_native_aux_edit_requires_both_keys(self):
        scan = gate['sensitive']
        binding = binding_path('linux-x64-gnu')
        with patch.dict(scan.__globals__, aux_edit_declared=lambda: False):
            self.assertIn('email', scan(AUX_POOL, binding))
        missing = gate['native_literals']() - {'sc.other'}
        with patch.dict(scan.__globals__, native_literals=lambda: missing):
            self.assertIn('email', scan(AUX_POOL, binding))

    def test_native_aux_edit_boundaries(self):
        scan = gate['sensitive']
        pool = AUX_POOL
        cases = (
            b'x' + pool, b'\xc3\xa9' + bytes(7) + pool, struct.pack('<d', 50.0) + pool[8:],
            pool[1:], pool[:-1], pool[:-8], pool[:8] + pool[-16:], pool + b'provider', pool + b'\0' + pool,
            pool.replace(b'aux.edit', b'mcp.test'), pool.replace(b'aux.edit', b'mcp.read'),
            pool.replace(b'aux.edit', b'aux.live'), pool.replace(b'evidence', b'abcdefgh'),
            pool.replace(b'sc.other', b'tl.retry'), pool.replace(b'@', b'%40'),
            pool + b'.org', pool + b'%2Eorg', pool + b'@example.org', pool + b'%40example.org',
            pool + b'+alias@example.org', pool + b'\0user@example.org',
        )
        for key in TARGETS:
            binding = binding_path(key)
            for i, case in enumerate(cases):
                with self.subTest(key=key, case=i):
                    self.assertIn('email', scan(case, binding))
            self.assertIn('email', scan(pool.decode(), binding))
            self.assertIn('private-reference', scan(pool + b'\0/' + b'home/runner/build', binding))
            self.assertIn('secret', scan(pool + b'\0sk-' + b'x' * 20, binding))
            self.assertIn('email', scan(pool, gate['PLUGIN'] + binding))
        for path in ('a.txt', binding_path('unknown')):
            self.assertIn('email', scan(pool, path))
        for path in gate['CONTACT_SETS']:
            self.assertIn('license-contacts', scan(pool, path))

    def test_native_email_boundaries(self):
        number = struct.pack('<d', 100.0).decode('ascii')
        pool = number + DARWIN_WORDS
        other = number + LINUX_WORDS
        cases = (
            'user@example.org', 'a@example.org', '\0alice@example.org', '\0' * 6 + 'a@example.org',
            '\0' * 6 + 'a%40example.org', 'alice%40example.com', 'user%40example%2Eorg',
            '\0' * 6 + 'a%40' + LINUX_WORDS, '%00' * 6 + 'a@' + LINUX_WORDS,
            number + 'example.org', number + 'example.com', number + 'explicitquestionsc.email',
            number + 'explicitquestionsite.org', number + 'explicitquestionmcp.test',
            number + 'explicitquestionmcp.read', number + 'explicitquestionfirst.rs',
            number + 'abcdefghquestionsc.other', number + 'sc.other',
            number + '@example.org', number + '%40example.org',
            pool[1:], pool[:-1], pool + '.com', pool + '%2Eorg', pool + '@example.org',
            pool + '+alias@' + 'sample.test', pool + '%40sample.test', other + '@example.org',
            other + '+alias@' + 'sample.test', other + '%40sample.test',
            pool + '  │channels@example.org', pool + '\0alice@example.com\0', other + '\0' + pool + '@example.org',
        )
        for key in TARGETS:
            for i, text in enumerate(cases):
                with self.subTest(key=key, case=i):
                    self.assertIn('email', gate['sensitive'](text, binding_path(key)))

    def test_native_email_scope(self):
        scan = gate['sensitive']
        for pool in literal_pools(100.0):
            for path in ('a.txt', 'a.ts', 'a.rs', 'a.js', 'doc.md', 'a.html', 'LICENSE',
                         binding_path('unknown'), gate['PLUGIN'] + binding_path('darwin-x64')):
                with self.subTest(path=path):
                    self.assertIn('email', scan(pool, path))
            for path in gate['CONTACT_SETS']:
                with self.subTest(path=path):
                    self.assertIn('license-contacts', scan(pool, path))
            for key in TARGETS:
                with self.subTest(key=key):
                    binding = binding_path(key)
                    self.assertIn('private-reference', scan(pool + '\0/{}/runner/build'.format('home'), binding))
                    self.assertIn('secret', scan(pool + '\0sk-' + 'x' * 20, binding))
        self.assertNotIn('email', scan('alice@example.com', 'a.ts'))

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
        nvmrc = (plugin['engines']['node'] + '\n').encode()

        def rules(manifest, name=path, node_version=nvmrc):
            files = {name: json.dumps(manifest).encode()}
            if node_version is not None:
                files['.nvmrc'] = node_version
            return [rule for _, rule in gate['metadata'](files)]

        self.assertEqual(rules(plugin), [])
        self.assertEqual(rules({**plugin, 'version': '1.2.3-rc.0+build.1'}), [])
        bindings = [binding_path(key) for key in TARGETS]
        multi = dict(plugin, files=bindings, os=['darwin', 'linux'], cpu=['arm64', 'x64'])
        self.assertEqual(rules(dict(multi, dsh={'bundle': {'platforms': ['darwin', 'linux']}})), [])
        for extra in (bindings[0], binding_path('unknown'), 'native/*.node', '**/*'):
            self.assertIn('public-package', rules(dict(multi, files=bindings + [extra])))
        self.assertIn('public-package', rules(dict(multi, dsh={'bundle': {'platforms': ['darwin']}})))
        self.assertIn('install-hook', rules(dict(plugin, scripts={})))
        for name in ('scripts/host/package.json', gate['PLUGIN'] + 'lib/nested/package.json',
                     'third_party/example/package.json'):
            self.assertIn('public-package', rules({}, name))
            self.assertIn('public-package', rules({'private': 1}, name))
            self.assertEqual(rules({'private': True}, name), [])
        for value in (True, False, None, 0):
            self.assertIn('public-package', rules({**plugin, 'private': value}))
        for key, value in [('name', 'other'), ('os', ['linux']), ('cpu', ['arm64', 'arm64']),
                           ('homepage', 'https://example.org'), ('bugs', {'url': 'https://example.org'}),
                           ('license', 'MIT'),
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

    def test_node_version(self):
        path = gate['PLUGIN'] + 'package.json'
        plugin = json.loads((CHECK.parents[1] / path).read_bytes())

        def rules(manifest, node_version):
            files = {path: json.dumps(manifest).encode()}
            if node_version is not None:
                files['.nvmrc'] = node_version
            return list(gate['metadata'](files))

        for raw in (b'26.1.0', b'26.1.0\n', b'26.1.0\n\n'):
            with self.subTest(raw=raw):
                self.assertEqual(rules({**plugin, 'engines': {'node': '26.1.0'}}, raw), [])
        for engines in ({'node': '26.1.1'}, {'node': '>=26'}, {'node': '26.1.0', 'npm': '12'}, {}, None):
            manifest = {k: v for k, v in plugin.items() if k != 'engines'}
            if engines is not None:
                manifest['engines'] = engines
            with self.subTest(engines=engines):
                self.assertEqual(rules(manifest, b'26.1.0\n'), [(path, 'node-version')])
        for raw in (None, b'', b'\n', b'  \t\r\n', b'26.1.0\r\n', b' 26.1.0\n', b'26.1.0 \n',
                    b' 26.1.0 \r\n', b'\n26.1.0\n', b'\xef\xbb\xbf26.1.0\n', b'v26.1.0\n',
                    b'>=26\n', b'26.1.0\n26.1.1\n', b'\xff'):
            with self.subTest(invalid=raw):
                self.assertEqual(rules(plugin, raw), [('.nvmrc', 'node-version')])
        self.assertEqual(list(gate['metadata']({'.nvmrc': b' \n'})), [('.nvmrc', 'node-version')])
        with patch.dict(gate['tree'].__globals__,
                        git=lambda *args, **_: b'120000 blob ' + b'0' * 40 + b'\t.nvmrc\0'):
            with self.assertRaisesRegex(ValueError, '^unsafe tree entry$'):
                gate['tree']('HEAD')
        with tempfile.TemporaryDirectory() as tmp:
            def git(*args):
                subprocess.run(['git', '-c', 'user.name=Fixture', '-c', 'user.email=fixture.invalid',
                                *args], cwd=tmp, check=True, capture_output=True)

            git('init', '-q')
            manifest = Path(tmp) / path
            manifest.parent.mkdir(parents=True)
            manifest.write_text(json.dumps({**plugin, 'engines': {'node': '26.1.0'}}))
            nvmrc = Path(tmp) / '.nvmrc'
            nvmrc.write_text('26.1.0\n')
            git('add', '.')
            git('commit', '-qm', 'match')
            ok = subprocess.run([sys.executable, '-B', str(CHECK)], cwd=tmp, capture_output=True)
            self.assertEqual(ok.returncode, 0)
            self.assertIn(b'checked', ok.stdout)
            nvmrc.write_text('26.1.1\n')
            dirty = subprocess.run([sys.executable, '-B', str(CHECK)], cwd=tmp, capture_output=True)
            self.assertEqual(dirty.returncode, 1)
            self.assertIn(b'dirty-tree', dirty.stdout)
            self.assertNotIn(b'node-version', dirty.stdout)
            git('commit', '-qam', 'mismatch')
            bad = subprocess.run([sys.executable, '-B', str(CHECK)], cwd=tmp, capture_output=True)
            self.assertEqual(bad.returncode, 1)
            self.assertIn(b'node-version', bad.stdout)
            nvmrc.write_text(' \n')
            git('commit', '-qam', 'empty')
            empty = subprocess.run([sys.executable, '-B', str(CHECK)], cwd=tmp, capture_output=True)
            self.assertEqual(empty.returncode, 1)
            self.assertIn(b'node-version', empty.stdout)
            nvmrc.unlink()
            git('commit', '-qam', 'missing')
            missing = subprocess.run([sys.executable, '-B', str(CHECK)], cwd=tmp, capture_output=True)
            self.assertEqual(missing.returncode, 1)
            self.assertIn(b'node-version', missing.stdout)
            (Path(tmp) / 'version.txt').write_text('26.1.0\n')
            nvmrc.symlink_to('version.txt')
            git('add', '.')
            git('commit', '-qm', 'symlink')
            linked = subprocess.run([sys.executable, '-B', str(CHECK)], cwd=tmp, capture_output=True)
            self.assertEqual(linked.returncode, 1)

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

    def test_native_build_records(self):
        collect = runpy.run_path(str(CHECK.with_name('package-manifest.py')))['collect']
        source = dict(commit='1' * 40, run_id='42', tools={'rustc': 'fixture'})
        keys = list(TARGETS)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            for key in keys:
                folder = root / ('native-' + key)
                folder.mkdir()
                path = folder / Path(binding_path(key)).name
                path.write_bytes(key.encode())
                digest = hashlib.sha256(path.read_bytes()).hexdigest()
                graph = json.dumps(dict(target=key, sha256=digest, rustc='fixture', packages=[key])).encode()
                (folder / f'{key}.json').write_bytes(graph)
                record = dict(source, target=key, name=path.name, bytes=len(key), sha256=digest,
                              graph_sha256=hashlib.sha256(graph).hexdigest())
                if key.startswith('darwin-'):
                    record['CDHash'] = 'a' * 40
                (folder / 'build.json').write_text(json.dumps(record))

            self.assertEqual(list(collect(root, keys, source)), keys)
            for invalid in [keys[:-1], keys * 2, ['unknown']]:
                with self.subTest(keys=invalid), self.assertRaises(ValueError):
                    collect(root, invalid, source)
            file = root / 'native-darwin-arm64/build.json'
            meta = json.loads(file.read_bytes())
            for field in meta:
                with self.subTest(field=field), self.assertRaises(ValueError):
                    file.write_text(json.dumps({**meta, field: 'wrong'}))
                    collect(root, keys, source)
            file.write_text('{"target": "wrong", ' + json.dumps(meta)[1:])
            with self.assertRaisesRegex(ValueError, 'duplicate-field'):
                collect(root, keys, source)
            file.write_text(json.dumps(meta))
            (file.parent / meta['name']).write_bytes(b'wrong')
            with self.assertRaisesRegex(ValueError, 'wrong-graph'):
                collect(root, keys, source)
            file.unlink()
            with self.assertRaisesRegex(ValueError, 'artifact-files'):
                collect(root, keys, source)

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
        for key in TARGETS:
            name = 'package/' + binding_path(key)
            gate['archive'](package(name=name, mode=0o755), {name: b'good'})
            with self.subTest(key=key), self.assertRaisesRegex(ValueError, 'tar-mode'):
                gate['archive'](package(name=name, mode=0o644), {name: b'good'})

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

    def test_binding_digests(self):
        keys = ['darwin-arm64', 'linux-x64-gnu']
        arm = macho(0x0100000c)
        a, b = (hashlib.sha256(data).hexdigest() for data in (arm, elf(62)))
        first, second = f'{keys[0]}={a}', f'{keys[1]}={b}'
        parse = gate['binding_digests']
        self.assertEqual(parse(keys, [second, first]), {'darwin-arm64': a, 'linux-x64-gnu': b})
        for values in ([], [a], [first], [first, first, second], [first, second, 'darwin-x64=' + a],
                       [first, 'linux-x64=' + b], [first, second[:-1]], [first, second + '=']):
            with self.subTest(values=values), self.assertRaises(ValueError):
                parse(keys, values)
        swapped = parse(keys, [f'{keys[0]}={b}', f'{keys[1]}={a}'])
        with self.assertRaisesRegex(ValueError, 'binding-digest'):
            gate['native'](arm, keys[0], swapped[keys[0]])

    def check_binding(self, key, data, outputs):
        def tool(*args):
            self.assertEqual(Path(args[-1]).read_bytes(), data)
            return outputs[args[:-1]]

        with patch.dict(gate['native'].__globals__, tool=tool):
            gate['native'](data, key, hashlib.sha256(data).hexdigest())

    def test_macho(self):
        command = ('llvm-objdump', '--macho', '--exports-trie')
        export = '0x003BBA1C  _napi_register_module_v1'
        for key, cpu in [('darwin-arm64', 0x0100000c), ('darwin-x64', 0x01000007)]:
            self.check_binding(key, macho(cpu), {command: 'Exports trie:\n' + export + '\n'})
        data = macho(0x0100000c)
        for bad in (data[:8], data[:64], macho(0x01000007), macho(0x0100000c, 2), elf(183),
                    data.replace(b'__LINKEDIT', b'__LINKXXXX')):
            with self.assertRaises(ValueError):
                self.check_binding('darwin-arm64', bad, {})
        for output in ('', export + '_extra', 'U _napi_register_module_v1',
                       '[re-export] _napi_register_module_v1 (from other)', export + ' [re-export]'):
            with self.subTest(output=output), self.assertRaisesRegex(ValueError, 'binding-export'):
                self.check_binding('darwin-arm64', data, {command: output})

    def test_elf(self):
        symbols, versions, dynamic = [('readelf', '-W', flag) for flag in ('--dyn-syms', '--version-info', '--dynamic')]
        export = '  2: 0000000000001300 11 FUNC GLOBAL DEFAULT 8 napi_register_module_v1'
        needs = ("Version needs section '.gnu.version_r' contains 1 entry:\n  0x0008: Name: GLIBC_2.17\n"
                 "  0x0010: Name: GLIBC_2.36  Flags: none\n  0x0020: Name: GLIBC_2.9  Flags: none\n"
                 "  0x0030: Name: GLIBCXX_3.4.39  Flags: none\n")
        outputs = {symbols: export, versions: needs + "Version definition section '.gnu.version_d':\n Name: GLIBC_9.0",
                   dynamic: ' 0x0000000000000001 (NEEDED)  Shared library: [libc.so.6]\n'}
        for key, cpu in [('linux-x64-gnu', 62), ('linux-arm64-gnu', 183)]:
            self.check_binding(key, elf(cpu), outputs)
        data = elf(62)
        for bad in (data[:8], data[:120], elf(183), elf(62, 2), macho(0x01000007),
                    data[:4] + b'\x01' + data[5:], data[:5] + b'\x02' + data[6:]):
            with self.assertRaises(ValueError):
                self.check_binding('linux-x64-gnu', bad, {})
        for output in ('', export + '_extra', export.replace(' 8 ', ' UND '), export.replace('FUNC', 'OBJECT'),
                       export.replace('GLOBAL', 'WEAK'), export.replace('DEFAULT', 'HIDDEN')):
            with self.subTest(output=output), self.assertRaisesRegex(ValueError, 'binding-export'):
                self.check_binding('linux-x64-gnu', data, {symbols: output})
        for version in ('2.39', '2.36.1', '2.100'):
            with self.subTest(version=version), self.assertRaisesRegex(ValueError, 'glibc-version'):
                self.check_binding('linux-x64-gnu', data, {**outputs, versions: needs.replace('2.36', version)})
        origin = '(RUNPATH) Library runpath: [$ORIGIN]'
        self.check_binding('linux-x64-gnu', data, {**outputs, dynamic: outputs[dynamic] + origin})
        for tag in ('(NEEDED) Shared library: [libnode.so.115]', '(NEEDED) Shared library: [/tmp/lib.so]',
                    '(RPATH) Library rpath: [/tmp/lib]', '(RUNPATH) Library runpath: [/build/lib]',
                    '(RUNPATH) Library runpath: [/tmp/build:[$ORIGIN]'):
            with self.subTest(tag=tag), self.assertRaisesRegex(ValueError, 'binding-(dependency|rpath)'):
                self.check_binding('linux-x64-gnu', data, {**outputs, dynamic: outputs[dynamic] + tag})

    def test_missing_native_tools(self):
        with patch('shutil.which', return_value=None):
            for name in ('llvm-objdump', 'readelf'):
                with self.assertRaisesRegex(ValueError, 'missing-' + name):
                    gate['tool'](name, '--version')


if __name__ == '__main__':
    unittest.main()
