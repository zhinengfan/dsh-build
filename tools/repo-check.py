#!/usr/bin/env python3
"""Inspect Git objects and the optional local package without printing matched data."""
import argparse
import ast
from collections import Counter
import datetime
from functools import cache
import hashlib
import io
import json
import math
import os
from pathlib import Path
import posixpath
import re
import shutil
import stat
import struct
import subprocess
import tarfile
import tempfile
import tokenize
import tomllib
from urllib.parse import unquote
import zlib

from native_targets import TARGETS, binding_path, shipping_targets

PLUGIN = 'packages/dsh-build-plugin/'
CRATE = 'crates/dsh-build-tui/'
LEDGER = 'docs/Reference/01-source-ledger.md'
BINDINGS = {binding_path(key) for key in TARGETS}
CONTACT_SETS = {
    'native/CARGO_LICENSES.txt': '1230a27b496ea9d8b7aaebbcfbe42f9646f33e2363068a6e54ab89b3397ab9db',
    'native/COPYRIGHT-library.html': '8ab3b87a3a805dfc438757e3c1540b675b89b37b16c00292c89aac9c0cf81a86',
}
LIMIT = 64 * 1024 * 1024
EPOCH = 499162500
ATTRIBUTION = (r'(?<!openai-)(?<![a-zA-Z0-9])(?i:codex|zcode)(?![a-zA-Z0-9])|\.artifacts/(?!release\b|demo-home\b)(?=[\w.-])'
               r'|(?<![A-Za-z])owner[- ]*(?:决定|批准|裁决|反馈|确认|要求|decision|approved|acceptance|feedback|confirmed|20\d\d)'
               r'|(?i:\bbatch[-_ ]?\d+)\b|批次?\s*\d+|第\s*\d+\s*轮|验收|拍板|终验|整改|独立复核|独立评审|评审进程|复审'
               r'|(?i:\b(?:agent note|change note|supersede note|runbook)\b)')
PROCESS = re.compile(ATTRIBUTION + r'|(?<![A-Za-z])Owner(?![a-z])|(?i:\bround-\d+\b)|Lead 派发' +
    r'|(?<![\da-zA-Z])(?!(?<=DELTA-)D0[1-7]\b)(?!(?<=\.\.)H-3\b)(?!D0[1-7] \((?:Grok|dsh-build))(?:PRD|golden[-_]batch\d+|J\d+[-_](?:[A-Z]+[-_])?\d+[a-z]?'
    r'|(?:DEC|OD|DF|AC|NP|UX|FA|K-F|[WCDEGITUHRSFABPLMN])[-_]?\d{1,3}[a-zA-Z]?'
    r'|FA-B-\w+|GE-[A-Z]?\d+|N-[A-Z]?\d+|N\s*[:§]\s*\d+)(?![a-zA-Z0-9])'
    r'|(?<!计划)评审|20\d\d-\d\d-\d\d(?![T ]\d\d:\d\d)|(?i:\b(?:review|audit|remediation)\b)')
DOCUMENT = re.compile(ATTRIBUTION + r'|(?<![A-Za-z])Owner(?![a-z]| approval\b)'
                      r'|20\d\d-\d\d-\d\d\s*(?:复核|收口|(?i:review|audit))')
EXCEPTION = re.compile(r'repo-check: allow (\d{4}-\d\d-\d\d) (\S.{3,})$')
SECRET = re.compile(
    r'(?:\b(?:AKIA|ASIA)[0-9A-Z]{16}\b|AIza[\w-]{35}|ya29\.[\w.-]{12,}|'
    r'(?:sk|rk)_(?:live|test)_[A-Za-z0-9]{12,}|whsec_[\w]{16,}|'
    r'\bsk-[A-Za-z0-9_-]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[\w]{20,}|'
    r'eyJ[\w-]{6,}\.[\w-]{6,}\.[\w-]{6,}|-----BEGIN (?:RSA |EC |OPENSSH )?PRIVATE KEY-----|'
    r'(?i:\b(?:set-cookie|cookie)\s*:\s*[\w.-]+=[^;\s]{3,}|\b(?:authorization\s*:\s*(?:basic|bearer|oauth)|bearer)\s+[a-z0-9+/=._-]{6,}|\bbasic\s+[a-z0-9+/]{8,}={1,2}|'
    r'\b(?:[A-Z0-9_]+_(?:API_KEY|SECRET|TOKEN)|AWS_SESSION_TOKEN)\s*=\s*[\w+/.=-]{12,}|'
    r'(?:api[_-]?key|access[_-]?token|refresh[_-]?token|client[_-]?secret|password|aws_secret_access_key)'
    r'["\x27]?\s*[:=]\s*["\x27][\w+/=.-]{12,}["\x27]|https?://[^/\s:@]+:[^/\s@]+@))')
PRIVATE = re.compile(r'/(?:Users|Volumes)/[^/\s]+|/(?:home/[^/\s]+|__w|root/\.(?:cargo|rustup)|github/workspace)/'
                     r'|(?:^|[/~])\.agents/|(?:task_|ctx_)[a-f0-9]{10,}|dispatch:[\w-]{6,}|apihub\.agnes-ai\.com|AGNES[_]API[_]KEY|Agnes[ ]AI', re.I)
EMAIL = re.compile(r'(?<!ssh://)(?<![\w.+-])[\w.+-]+@([a-z0-9.-]+\.[a-z]{2,})\b', re.I)
FLOAT_AT = re.compile(r'(?<=\0{6}[\w.+-])@', re.ASCII)
LITERAL_RUN = re.compile(r'(?:[A-Za-z.]{8}){2,}(?=%40|[^\w.%-]|\Z)')
RANDOM = re.compile(r'(?<![\w./+-])[A-Za-z0-9+/_-]{32,}={0,2}(?![\w/+_-])')
SOURCE = re.compile(r'\.(?:rs|js|mjs|ts|py|sh)$')
LOCAL_REFS = {'96654d7', 'bf3e03e', '197778e', 'f99587a3', '54773e2', '04cb325',
              '4cdea79', 'e800c08', 'f881670', '2453975a', '38683bb0'}


def git(*args, data=None):
    return subprocess.check_output(['git', *args], input=data, stderr=subprocess.DEVNULL)


def tree(ref):
    entries = {}
    for row in git('ls-tree', '-rz', ref).split(b'\0'):
        if not row:
            continue
        info, path = row.split(b'\t', 1)
        mode, kind, oid = info.split()
        if mode not in (b'100644', b'100755') or kind != b'blob':
            raise ValueError('unsafe tree entry')
        entries[path.decode()] = oid
    blobs = io.BytesIO(git('cat-file', '--batch', data=b'\n'.join(entries.values()) + b'\n'))
    files = {}
    for name, oid in entries.items():
        actual, kind, size = blobs.readline().split()
        if actual != oid or kind != b'blob':
            raise ValueError('unexpected blob')
        files[name] = blobs.read(int(size))
        if blobs.read(1) != b'\n':
            raise ValueError('short blob')
    return files


@cache
def native_literals():
    # Only standalone eight-byte words and translation keys with a two-letter namespace.
    entries = git('grep', '--no-color', '-hoE', r'"[A-Za-z]{8}"|\([A-Z_]+, "[a-z]{2}\.[a-z]{5}"',
                  'HEAD', '--', CRATE + 'src/*.rs')
    return set(re.findall(r'"([^"]+)"', entries.decode()))


@cache
def aux_edit_declared():
    source = git('show', 'HEAD:' + CRATE + 'src/i18n.rs')
    return re.search(rb'(?m)^[ \t]*\(AUX_EDIT, "aux\.edit",', source) is not None


def native_separator(match, raw):
    text, start = match.string, match.end()
    if text.startswith(('@', '%40'), start):
        return ''  # Keep the next separator attached to the one-character local part.
    run = LITERAL_RUN.match(text, start)
    if not run or '.' not in run[0]:
        return '@'
    words = native_literals()
    for i in range(start, run.end(), 8):
        word = text[i:i + 8]
        if word in words:
            continue
        if not (word == 'aux.edit' and i > start and text[i + 8:run.end()] == 'sc.other'
                and raw is not None and raw.end() % 8 == 0
                and raw.string[raw.end() - 8:raw.end()] == struct.pack('<d', 100.0)
                and aux_edit_declared()):
            return '@'
    return '\0'


def sensitive(data, name):
    text = data.decode(errors='replace') if isinstance(data, bytes) else data
    decoded = unquote(text)
    compact = re.sub(r'["\x27]\s*\+\s*["\x27]|\\n|\\?\r?\n[ \t]*', '', decoded)
    if (PRIVATE.search(decoded) or PRIVATE.search(compact)
            or (name in BINDINGS and str(Path.cwd()) + '/' in decoded)):
        yield 'private-reference'
    if SECRET.search(decoded) or SECRET.search(compact) or SECRET.search(
            re.sub(r'(?<=[\w-])/(?=[\w-])', '', compact)):
        yield 'secret'
    if name in BINDINGS:
        # UTF-8 replacement changes offsets but preserves the order of these ASCII markers.
        raw = re.finditer(FLOAT_AT.pattern.encode(), data) if isinstance(data, bytes) else iter(())
        # Split only the float boundary so the whole literal run can start another address.
        separated = FLOAT_AT.sub(lambda match: native_separator(match, next(raw, None)), text)
        if EMAIL.search(unquote(separated) if separated != text else decoded):
            yield 'email'
        return
    if name in CONTACT_SETS:
        contacts = sorted({m[0].lower() for m in EMAIL.finditer(decoded)})
        if hashlib.sha256('\n'.join(contacts).encode()).hexdigest() != CONTACT_SETS[name]:
            yield 'license-contacts'
    for match in EMAIL.finditer(decoded) if name not in CONTACT_SETS else ():
        if match[1].lower() not in {'example.com', 'example.org', 'example.net', 'example.test', 'test.invalid', 'example.invalid'}:
            yield 'email'
            break
    for match in RANDOM.finditer(text):
        word = match[0]
        if not all(re.search(pattern, word) for pattern in ('[A-Z]', '[a-z]', '[0-9]')):
            continue
        if word.startswith(('sha512-', 'sha256-', 'sha1-')) and name.endswith(('lock.yaml', 'lock.json')):
            continue
        freq = Counter(word)
        if -sum(n / len(word) * math.log2(n / len(word)) for n in freq.values()) >= 4.45:
            yield 'high-entropy'
            break


def exempt(line):
    match = EXCEPTION.search(line.strip())
    if not match:
        return False
    try:
        return datetime.date.fromisoformat(match[1]) > datetime.date.today()
    except ValueError:
        return False


def comments(text, name='source.ts'):
    if name.endswith('.md'):
        yield from text.splitlines()
        return
    if name.endswith('.py'):
        for token in tokenize.generate_tokens(io.StringIO(text).readline):
            if token.type == tokenize.COMMENT:
                yield token.string
        for node in ast.walk(ast.parse(text)):
            if isinstance(node, (ast.Module, ast.ClassDef, ast.FunctionDef, ast.AsyncFunctionDef)):
                yield from (ast.get_docstring(node, clean=False) or '').splitlines()
        return
    if name.endswith(('.sh', '.yml', '.yaml')):
        block = None
        for line in text.splitlines():
            if block is not None:
                if not line.strip() or len(line) - len(line.lstrip()) > block:
                    continue
                block = None
            for match in re.finditer(r'''"(?:\\.|[^"\\])*"|'[^']*'|\\.|#.*''', line):
                if match[0].startswith('#'):
                    yield match[0]
                    line = line[:match.start()]
                    break
            if not name.endswith('.sh') and re.search(r':\s*[>|][-+0-9]*\s*$', line):
                block = len(line) - len(line.lstrip())
        return
    rust = name.endswith('.rs')
    literal = (r"b?r(#*)\".*?\"\1|'(?:\\.|[^'\\\n])'" if rust else
               r"""`(?:\\.|[^`\\])*`|'(?:\\.|[^'\\\n])*'|(?<=[=(,!:])\s*/(?![*/])(?:\\.|[^/\\\n])+/[a-z]*""")
    lexer = re.compile(literal + r'|"(?:\\.|[^"\\])*"|//[^\n]*|/\*.*?\*/', re.S)
    for match in lexer.finditer(text):
        if match[0].startswith(('//', '/*')):
            yield from match[0].splitlines()


def source_rules(name, text, ledger):
    if re.search(r'(?m)^\s*(?://|/\*|\*)\s*(?:@ts-nocheck\b|eslint-disable(?!-next-line|-line)\b)', text):
        yield 'file-exemption'
    for line in comments(text, name):
        for sha in re.findall(r'(?<![\w])([a-f0-9]{7,40})(?!\w)', line):
            if sha in LOCAL_REFS or re.search(r'\b' + sha + r'[0-9a-f]*\b', ledger) or sha.isdigit():
                continue
            if any(c.isdigit() for c in sha) or re.search('upstream|grok|commit|revision|上游', line, re.I):
                yield 'unregistered-revision'
    code = '\n'.join(l for l in text.splitlines() if not exempt(l))
    if '/config/' in '/' + name and re.search(r'\brealpathSync\s*\(', code) and re.search(
            r'\b(?:writeFile(?:Sync|Atomic)?|appendFileSync|renameSync)\s*\(', code):
        if name not in {PLUGIN + 'src/config/workspace-file.ts', PLUGIN + 'lib/config/workspace-file.js'} or not all(x in code for x in (
                'O_NOFOLLOW', 'lstatSync(', 'current.ino !== opened.ino', 'mode: check()',
                'writeFileAtomic(path, data, { mode: check() })')) or re.search(r'\b(?:writeFileSync|writeFileAtomic|writeFile|renameSync|appendFileSync)\s*\(',
                code.replace('writeFileAtomic(path, data, { mode: check() })', '', 1)):
            yield 'unsafe-workspace-write'
    if re.search(r'\b(?:spawn(?:Sync)?|execFile(?:Sync)?|nodeExecFile|execSync)\s*\(', code) and re.search(
            r'\benv\s*:\s*(?:\{[^{}]*?\.\.\.\s*)?process\.env\b', code):
        yield 'inherited-environment'


def links(files):
    anchors = {}
    for name, body in files.items():
        if not name.endswith('.md'):
            continue
        seen = set()
        for heading in re.findall(r'^#{1,6}\s+(.+)', body.decode(), re.M):
            heading = re.sub(r'\[([^]]+)\]\([^)]+\)', r'\1', heading.strip())
            base = re.sub(r'[^\w -]', '', heading.lower()).replace(' ', '-')
            slug, i = base, 0
            while slug in seen:
                i += 1
                slug = base + '-' + str(i)
            seen.add(slug)
        anchors[name] = seen
    for name in anchors:
        for ref in re.findall(r'\]\(([^)\s]+)', files[name].decode()):
            if re.match(r'[\w+.-]+:|//', ref):
                continue
            path, _, anchor = unquote(ref).partition('#')
            key = posixpath.normpath(posixpath.join(posixpath.dirname(name), path)) if path else name
            if key not in files and not any(f.startswith(key + '/') for f in files):
                yield name, 'broken-link'
            elif anchor and anchor not in anchors.get(key, ()):
                yield name, 'broken-anchor'


PREPACK = 'python3 scripts/pack-notices.py'
NUMBER = r'(?:0|[1-9][0-9]*)'
PRERELEASE = rf'(?:{NUMBER}|[0-9]*[A-Za-z-][0-9A-Za-z-]*)'
SEMVER = re.compile(rf'{NUMBER}\.{NUMBER}\.{NUMBER}(?:-{PRERELEASE}(?:\.{PRERELEASE})*)?'
                    r'(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?')


def metadata(files):
    nvmrc = files.get('.nvmrc')
    nvmrc_version = None
    if nvmrc is not None:
        try:
            text = nvmrc.decode().rstrip('\n')
        except UnicodeDecodeError:
            text = ''
        if SEMVER.fullmatch(text):
            nvmrc_version = text
        else:
            yield '.nvmrc', 'node-version'
    elif PLUGIN + 'package.json' in files:
        yield '.nvmrc', 'node-version'
    for name, data in files.items():
        if name.endswith('/package.json') or name == 'package.json':
            obj = json.loads(data)
            plugin = name == PLUGIN + 'package.json'
            scripts = obj.get('scripts', {})
            if (not isinstance(scripts, dict)
                    or any(key.startswith(('pre', 'post', 'pnpm:')) or key in {'install', 'publish', 'version', 'dependencies'}
                           for key in scripts if key != 'prepack')
                    or (scripts.get('prepack') != PREPACK if plugin else 'prepack' in scripts)):
                yield name, 'install-hook'
            if plugin:
                try:
                    targets = shipping_targets(obj)
                except (ValueError, AttributeError):
                    targets = []
                keywords = obj.get('keywords')
                version = obj.get('version')
                if (not targets or 'private' in obj or obj.get('name') != '@dsh-build/tui'
                        or obj.get('homepage') != 'https://github.com/zhinengfan/dsh-build#readme'
                        or obj.get('bugs') != {'url': 'https://github.com/zhinengfan/dsh-build/issues'}
                        or obj.get('license') != 'Apache-2.0'
                        or not isinstance(keywords, list) or not keywords
                        or not all(isinstance(word, str) and word.strip() for word in keywords)
                        or not isinstance(version, str) or not SEMVER.fullmatch(version)
                        or obj.get('publishConfig') != {'access': 'public', 'registry': 'https://registry.npmjs.org/'}
                        or obj.get('repository') != {'type': 'git', 'directory': PLUGIN.rstrip('/'),
                                                     'url': 'git+https://github.com/zhinengfan/dsh-build.git'}):
                    yield name, 'public-package'
                if nvmrc_version is not None and obj.get('engines') != {'node': nvmrc_version}:
                    yield name, 'node-version'
            elif obj.get('private') is not True:
                yield name, 'public-package'
            repo = str(obj.get('repository', ''))
        elif name.endswith('Cargo.toml') and not name.startswith('third_party/'):
            repo = '\n'.join(re.findall(r'(?m)^\s*repository\s*=.*', data.decode()))
            if name == CRATE + 'Cargo.toml':
                package = tomllib.loads(data.decode()).get('package', {})
                if package.get('publish') is not False:
                    yield name, 'publishable-crate'
        else:
            continue
        if re.search(r'(?:deepseek-ai|xai-org)[:/]', repo, re.I):
            yield name, 'repository'
    for name in files:
        if name != 'NOTICE' and not name.startswith(CRATE + 'licenses/NOTICE'):
            continue
        text = files.get(name, b'').decode()
        for path in re.findall(r'(?<![\w/])(?:crates/(?!codegen/|ratcn/)|third_party/|src/|packages/|scripts/|tools/|docs/)[\w./-]+', text):
            key = (CRATE if path.startswith('src/') else '') + path.rstrip('.')
            if key not in files and not any(f.startswith(key.rstrip('/') + '/') for f in files):
                yield name, 'notice-path'
    lock = files.get(CRATE + 'Cargo.lock', b'').decode()
    manifest = files.get(CRATE + 'Cargo.toml', b'').decode()
    inline = CRATE + 'licenses/NOTICE-xai-ratatui-inline'
    if manifest or inline in files:
        for dep in ('ratatui', 'ratatui-core'):
            match = re.search(r'name = "' + dep + r'"\nversion = "([^"]+)"', lock)
            versions = re.findall(r'\b' + dep + r'\s+v?(\d+\.\d+\.\d+)', files.get(inline, b'').decode(), re.I)
            if not match or versions != [match[1]] or (dep == 'ratatui' and not re.search(
                    r'(?m)^ratatui\s*=.*"=' + re.escape(match[1]) + '"', manifest)):
                yield inline, 'terminal-version'


TERMINAL_PROVENANCE = {
    CRATE + 'src/terminal/backend.rs': 'ef6d81c73b08666e336b1dda28ac922aff8fd67cef304542220a02184af7c79d',
    CRATE + 'tests/terminal_provenance.rs': '279eaad1ab65227401b0cf46351d2fed7c5094a8b0bec350214c759c179d8cb7',
}


def process_lines(files):
    return Counter((name, line) for name, data in files.items()
                   if (SOURCE.search(name) or name.endswith(('.md', '.yml', '.yaml')))
                   and not name.startswith(('third_party/', PLUGIN + 'lib/'))
                   and (name not in TERMINAL_PROVENANCE or hashlib.sha256(data).hexdigest() != TERMINAL_PROVENANCE[name])
                   for line in comments(data.decode(), name)
                   if (DOCUMENT if name.endswith('.md') else PROCESS).search(line))


def inspect(files):
    yield from links(files)
    yield from metadata(files)
    ledger = files.get(LEDGER, b'').decode()
    for name, data in files.items():
        text = data.decode(errors='replace')
        for rule in sensitive(name + '\n' + text, name):
            yield name, rule
        if SOURCE.search(name):
            for rule in source_rules(name, text, ledger):
                yield name, rule


def require(ok, reason):
    if not ok:
        raise ValueError(reason)


def local_bytes(file, maximum=LIMIT):
    path = Path(os.path.abspath(file))
    for parent in reversed(path.parents):
        require(stat.S_ISDIR(parent.lstat().st_mode), 'linked-parent')
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and info.st_size <= maximum, 'invalid-file')
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW), 'rb') as stream:
        return stream.read(maximum + 1)


def tool(name, *args):
    command = [name, *args]
    if not shutil.which(name):
        require(name == 'llvm-objdump' and shutil.which('xcrun'), 'missing-' + name)
        command.insert(0, 'xcrun')
    result = subprocess.run(command, capture_output=True, text=True, env={**os.environ, 'LC_ALL': 'C'})
    require(result.returncode == 0 and not result.stderr, name + '-failed')
    return result.stdout


def macho(data, target, path):
    require(len(data) >= 32, 'short-binding')
    magic, cpu, _, kind, count, size = struct.unpack_from('<6I', data)
    require((magic, cpu, kind) == (0xfeedfacf, target.cpu, 6), 'binding-header')
    require(0 < count < 4096 and size <= len(data) - 32, 'binding-size')
    offset, segments = 32, set()
    for _ in range(count):
        require(offset + 8 <= 32 + size, 'binding-command')
        cmd, length = struct.unpack_from('<II', data, offset)
        require(length >= 8 and offset + length <= 32 + size, 'binding-command')
        if cmd == 0x19:
            require(length >= 72, 'binding-segment')
            seg, start, length_on_disk = struct.unpack_from('<16s16xQQ', data, offset + 8)
            require(start + length_on_disk <= len(data), 'binding-truncated')
            if length_on_disk:
                segments.add(seg.rstrip(b'\0'))
        offset += length
    require(offset == 32 + size and {b'__TEXT', b'__LINKEDIT'} <= segments, 'binding-layout')
    exports = tool('llvm-objdump', '--macho', '--exports-trie', path)
    require(re.search(r'^[ \t]*0x[\da-fA-F]+[ \t]+_napi_register_module_v1[ \t]*$', exports, re.M),
            'binding-export')


def elf(data, target, path):
    require(len(data) >= 64, 'short-binding')
    require(data[:7] == b'\x7fELF\x02\x01\x01'
            and struct.unpack_from('<HHI', data, 16) == (3, target.cpu, 1), 'binding-header')
    phoff, shoff, size, phsize, phnum, shsize, shnum, shstrndx = struct.unpack_from('<QQ4x6H', data, 32)
    require(size == 64 and phsize == 56 and shsize == 64 and phnum and 0 < shstrndx < shnum
            and 64 <= phoff <= len(data) - phnum * phsize
            and 64 <= shoff <= len(data) - shnum * shsize, 'binding-layout')
    symbols = tool('readelf', '-W', '--dyn-syms', path)
    require(re.search(r'^\s*\d+:\s+[\da-fA-F]+\s+\d+\s+FUNC\s+GLOBAL\s+(?:DEFAULT|PROTECTED)'
                      r'\s+[1-9]\d*\s+napi_register_module_v1[ \t]*$', symbols, re.M), 'binding-export')
    versions = tool('readelf', '-W', '--version-info', path)
    needs = [tuple(map(int, version.split('.')))
             for section in re.split(r'(?m)(?=^Version )', versions) if section.startswith('Version needs section ')
             for version in re.findall(r'\bName:\s+GLIBC_(\d+(?:\.\d+)+)(?=\s|$)', section)]
    require(needs and max(needs) <= tuple(map(int, target.minimum.split('.'))), 'glibc-version')
    dynamic = tool('readelf', '-W', '--dynamic', path)
    libraries = re.findall(r'\(NEEDED\)\s+Shared library: \[(.*)\]$', dynamic, re.M)
    require(libraries and all(re.fullmatch(r'[\w.+-]+', lib) and not lib.startswith('libnode')
                              for lib in libraries), 'binding-dependency')
    for line in dynamic.splitlines():
        if '(RPATH)' in line or '(RUNPATH)' in line:
            value = re.search(r'\[(.*)\]$', line)
            require(value and value[1] in {'$ORIGIN', '${ORIGIN}'}, 'binding-rpath')


def native(data, key, digest):
    require(hashlib.sha256(data).hexdigest() == digest, 'binding-digest')
    target = TARGETS[key]
    with tempfile.NamedTemporaryFile(suffix='.node') as binding:
        binding.write(data)
        binding.flush()
        check = macho if target.format == 'Mach-O' else elf
        check(data, target, binding.name)


def binding_digests(keys, values):
    digests = {}
    for value in values:
        key, _, digest = value.partition('=')
        require(key in keys and key not in digests and re.fullmatch('[a-fA-F0-9]{64}', digest),
                'invalid-binding-digest')
        digests[key] = digest.lower()
    require(digests.keys() == set(keys), 'missing-binding-digest')
    return digests


def expected_files(files, values):
    manifest = json.loads(files[PLUGIN + 'package.json'])
    digests = binding_digests(shipping_targets(manifest), values)
    scripts = manifest.pop('scripts')
    require(scripts.pop('prepack') == PREPACK, 'prepack')
    manifest['scripts'] = scripts
    result = {'package.json': json.dumps(manifest, ensure_ascii=False, indent=2).encode(),
              'LICENSE': files['LICENSE'], 'NOTICE': files['NOTICE']}
    for name in ['README.md', 'agent-presets.patch.yml', 'cordis.patch.yml']:
        result[name] = files[PLUGIN + name]
    for path, body in files.items():
        if path.startswith(PLUGIN + 'lib/') and path.endswith(('.js', '.js.map', '.d.ts', '/THIRD_PARTY_LICENSES.txt')):
            result[path[len(PLUGIN):]] = body
    bindings = {binding_path(key): key for key in digests}
    for path in (*bindings, *CONTACT_SETS):
        result[path] = local_bytes(PLUGIN + path)
        if path in bindings:
            key = bindings[path]
            native(result[path], key, digests[key])
        require(not any(sensitive(result[path], path)), 'private-build-data')
    return {'package/' + key: data for key, data in result.items()}


def archive(blob, expected):
    require(blob[:10] == bytes([31, 139, 8, 0, 0, 0, 0, 0, 0, 255]), 'gzip-header')
    decoder = zlib.decompressobj(31)
    body = decoder.decompress(blob, 2 * LIMIT + 1)
    require(decoder.eof and not decoder.unused_data and len(body) <= 2 * LIMIT, 'gzip-size-or-trailer')
    offset, seen = 0, set()
    while offset + 512 <= len(body) and body[offset:offset + 512] != bytes(512):
        header = body[offset:offset + 512]
        require(header[156:157] == tarfile.REGTYPE, 'tar-type')
        entry = tarfile.TarInfo.frombuf(header, 'utf8', 'strict')
        name = entry.name
        require('node_modules' not in name.split('/'), 'tar-node-modules')
        require(name in expected and name not in seen, 'tar-member')
        seen.add(name)
        require(0 <= entry.size <= LIMIT and entry.size == len(expected[name]), 'tar-size')
        require(not (entry.uid or entry.gid or entry.uname or entry.gname or entry.linkname)
                and entry.mtime == EPOCH and not any(header[265:329]), 'tar-metadata')
        require(entry.mode == (0o755 if name.removeprefix('package/') in BINDINGS else 0o644), 'tar-mode')
        start = offset + 512
        end = start + entry.size
        offset = (end + 511) // 512 * 512
        require(body[start:end] == expected[name] and not any(body[end:offset]), 'tar-content')
    require(seen == set(expected) and len(body) - offset >= 1024 and not any(body[offset:]), 'tar-inventory')


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument('--tgz', type=Path)
    parser.add_argument('--node-sha256', action='append', default=[], metavar='KEY=SHA256',
                        help='Required once per shipped binding with --tgz.')
    args = parser.parse_args()
    require(not args.node_sha256 or args.tgz, 'digest-without-package')
    require(not args.tgz or args.node_sha256, 'missing-binding-digest')
    head = git('rev-parse', '--verify', 'HEAD').strip().decode()
    files = tree(head)
    findings = Counter(rule for _, rule in inspect(files))
    if git('status', '--porcelain=v1', '-z', '--untracked-files=all'):
        findings['dirty-tree'] += 1
    blocking = sum(process_lines(files).values())
    print('process-comment-lines', blocking, 'blocking', blocking)
    if blocking:
        findings['process-comments'] = blocking
    if args.tgz:
        archive(local_bytes(args.tgz), expected_files(files, args.node_sha256))
    require(head == git('rev-parse', 'HEAD').strip().decode(), 'changed-head')
    for rule, count in sorted(findings.items()):
        print(rule, count)
    if not findings:
        print('checked', len(files), 'files')
    return int(bool(findings))


if __name__ == '__main__':
    try:
        raise SystemExit(main())
    except Exception as exc:
        print('check failed:', exc.args[0] if type(exc) is ValueError and exc.args
              and re.fullmatch('[a-z-]+', str(exc.args[0])) else type(exc).__name__)
        raise SystemExit(1)
