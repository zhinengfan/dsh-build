import assert from 'node:assert/strict';
import test from 'node:test';
import { access, lstat, mkdtemp, mkdir, realpath, rm, stat, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setUiLocale } from '../src/i18n.js';
import { parseOrcaFile, runOrcaFile } from '../src/runtime/orca-file.js';

setUiLocale('en');
type Dependencies = NonNullable<Parameters<typeof runOrcaFile>[4]>;
const cwd = '/repo/src';
const signal = new AbortController().signal;

const local = { hostId: 'local', path: '/repo', address: { environment: 'local', worktree: 'identity:wt2:local:123' } };
function fixture(overrides: Partial<Dependencies> = {}, workspace: unknown = local) {
  const probes: Parameters<Dependencies['execFile']>[] = [];
  const calls: Parameters<Dependencies['execFile']>[] = [];
  const deps: Dependencies = {
    env: { TERM_PROGRAM: 'oRcA' },
    git: async () => '',
    probe: async (dir) => {
      assert.equal(dir, cwd);
      return { dirStatus: 'dir', repoStatus: 'repo', worktreeRoot: '/repo' };
    },
    access: async () => {},
    stat: async () => ({ isFile: () => true }),
    lstat: async () => ({}),
    realpath: async (path) => path,
    execFile: async (...args) => calls.push(args),
    ...overrides,
  };
  const execute = deps.execFile;
  deps.execFile = async (...args) => {
    if (args[1][0] !== 'worktree') return execute(...args);
    probes.push(args);
    if (workspace instanceof Error) throw workspace;
    return { stdout: JSON.stringify({ ok: true, result: { worktree: workspace } }) };
  };
  return {
    calls, probes,
    run: (action: 'open' | 'diff', input: Parameters<typeof runOrcaFile>[1]) => runOrcaFile(action, input, cwd, signal, deps),
  };
}

test('open resolves one quoted path from the session and uses the same local CLI for verification', async () => {
  const env = { ORCA_PANE_KEY: 'pane' };
  const { calls, probes, run } = fixture({ env: { ...env, ORCA_CLI_COMMAND: '/my tools/orca', ORCA_TOKEN: 'fixture' } });
  assert.equal((await run('open', ' "../a b;$(cmd)" ')).kind, 'success');
  assert.deepEqual(probes, [['/my tools/orca', ['worktree', 'current', '--json'], { cwd, env, timeout: 5000, signal }]]);
  assert.deepEqual(calls, [['/my tools/orca', ['file', 'open', '--path=a b;$(cmd)', '--worktree=' + local.address.worktree, '--focus'],
    { cwd, env, timeout: 5000, signal }]]);
});

test('diff always focuses, accepts explicit focus and preserves staged', async () => {
  const { calls, run } = fixture();
  for (const input of ["--focus 'a b' --staged", "--staged --focus 'a b'", "'a b' --staged --focus"]) {
    assert.equal((await run('diff', input)).kind, 'success');
    assert.deepEqual(calls.pop()?.slice(0, 2), ['orca',
      ['file', 'diff', '--path=src/a b', '--worktree=' + local.address.worktree, '--staged', '--focus']]);
  }
  await run('diff', 'a');
  assert.deepEqual(calls[0]?.[1], ['file', 'diff', '--path=src/a', '--worktree=' + local.address.worktree, '--focus']);
});

test('timeline paths infer staged-only changes but never override an explicit picker side', async () => {
  const queries: string[][] = [];
  const { calls, run } = fixture({
    git: async (dir, args, active) => {
      assert.equal(dir, cwd);
      assert.equal(active, signal);
      queries.push(args);
      if (args.at(-1) === '/repo/src/fail') throw new Error('status unavailable');
      return 'M  src/a\0';
    },
  });
  for (const input of [{ path: 'a' }, { path: 'a', staged: false }, { path: 'fail' }]) {
    assert.equal((await run('diff', input)).kind, 'success');
  }
  assert.deepEqual(queries, ['a', 'fail'].map(path => ['status', '--porcelain=v1', '-z', '--', cwd + '/' + path]));
  assert.deepEqual(calls.map(([, argv]) => [argv[1], argv.includes('--staged'), argv.at(-1)]), [
    ['diff', true, '--focus'], ['diff', false, '--focus'], ['diff', false, '--focus'],
  ]);
});

test('usage errors do not launch Orca', async () => {
  const { calls, run } = fixture();
  for (const action of ['open', 'diff'] as const) {
    for (const input of ['', '--focus', 'a b', '"a" "b"', 'a --bad', '"a', "''", '--focus a --focus']) {
      assert.match((await run(action, input)).text, action === 'open' ? /Invalid file path/ : /Usage: \/diff/);
    }
  }
  assert.match((await run('open', 'a --staged')).text, /Invalid file path/);
  assert.equal(calls.length, 0);
});

test('outside Orca or with uncertain worktree identity, refuse to launch', async () => {
  const outside = fixture({ env: { TERM_PROGRAM: 'Other', ORCA_PANE_KEY: ' ' } });
  assert.match((await outside.run('open', 'a')).text, /inside Orca/);
  assert.equal(outside.calls.length, 0);
  const failed = fixture({ probe: async () => { throw new Error('unavailable'); } });
  assert.match((await failed.run('diff', 'a')).text, /Cannot identify/);
  assert.equal(failed.calls.length + failed.probes.length, 0);
  for (const repoStatus of ['unknown', 'missing', 'git-unavailable', 'repo'] as const) {
    const unknown = fixture({ probe: async () => ({ dirStatus: 'dir', repoStatus }) });
    for (const action of ['diff', 'open'] as const) {
      assert.match((await unknown.run(action, 'a')).text, /Cannot identify/);
    }
    assert.equal(unknown.calls.length + unknown.probes.length, 0);
  }
});

test('local repo and folder selectors reach Orca unchanged', async () => {
  for (const [repoStatus, worktree] of [
    ['repo', 'id:abc::/repo'], ['not-git', 'id:abc::/repo'],
    ['not-git', 'folder:123'], ['not-git', 'id:folder:123'],
  ] as const) {
    const { run, calls } = fixture({
      probe: async () => repoStatus === 'repo'
        ? { dirStatus: 'dir', repoStatus, worktreeRoot: '/repo' }
        : { dirStatus: 'dir', repoStatus },
    }, { ...local, id: worktree.replace(/^id:/, ''), repoId: 'abc', address: { ...local.address, worktree } });
    assert.equal((await run('open', 'a')).kind, 'success', worktree);
    assert.deepEqual(calls[0]?.[1], ['file', 'open', '--path=src/a', '--worktree=' + worktree, '--focus']);
  }
});

test('verified non-Git folders focus the original file for both actions without --staged', async () => {
  const { calls, run } = fixture({
    env: { ORCA_WORKTREE_ID: 'folder:123' },
    probe: async () => ({ dirStatus: 'dir', repoStatus: 'not-git' }),
  }, { ...local, path: cwd, address: { environment: 'local', worktree: 'folder:123' } });
  assert.equal((await run('open', 'a --focus')).kind, 'success');
  assert.deepEqual(await run('diff', 'a --staged'), { kind: 'success', text: 'Opened a in Orca' });
  assert.deepEqual(calls.map(call => call[1]), Array(2).fill(['file', 'open', '--path=a', '--worktree=folder:123', '--focus']));
});

const absent = Object.assign(new Error('missing'), { code: 'ENOENT' });

test('non-Git fallback is an ordinary open with all local workspace and path checks', async () => {
  const probe = async () => ({ dirStatus: 'dir', repoStatus: 'not-git' } as const);
  const { run, calls } = fixture({
    probe,
    realpath: async path => path.replace('/repo/src/link', '/elsewhere'),
    stat: async path => {
      if (path.endsWith('/gone')) throw absent;
      return { isFile: () => !path.endsWith('/dir') };
    },
  });
  for (const path of ['gone', 'dir', '../../other', 'link/escape']) {
    assert.equal((await run('diff', { path, staged: true })).kind, 'error', path);
  }
  assert.deepEqual(calls, []);
  for (const workspace of [
    { ...local, hostId: 'remote' }, { ...local, path: '/other' },
    { ...local, address: { ...local.address, worktree: 'path:/repo' } },
    { ...local, identity: { executionHostId: 'remote' } }, new Error('selector_not_found'), {},
  ]) {
    const rejected = fixture({ probe }, workspace);
    assert.equal((await rejected.run('diff', 'a')).kind, 'error');
    assert.deepEqual(rejected.calls, []);
  }
  const wrongId = fixture({ probe, env: { ORCA_WORKTREE_ID: 'folder:wrong' } });
  assert.equal((await wrongId.run('diff', 'a')).kind, 'error');
  assert.deepEqual(wrongId.calls, []);
  const wrongDirectory = fixture({ probe: async () => ({ ...await probe(), dir: '/repo/other' }) });
  assert.equal((await wrongDirectory.run('diff', 'a')).kind, 'error');
  assert.deepEqual(wrongDirectory.calls, []);
});

test('folder discovery precedes file reads and rejects outside paths without probing them', async () => {
  const touched: string[] = [];
  const deps: Partial<Dependencies> = {
    probe: async () => ({ dirStatus: 'dir', repoStatus: 'not-git' }),
    realpath: async path => { touched.push(path); return path; },
    stat: async path => { touched.push(path); return { isFile: () => true }; },
    access: async path => { touched.push(path); },
  };
  assert.equal((await fixture(deps, {}).run('open', 'file')).kind, 'error');
  assert.deepEqual(touched, []);
  assert.equal((await fixture(deps).run('diff', '/other/file')).kind, 'error');
  assert.deepEqual(touched, ['/repo', cwd]);
});

test('a symlink cannot trigger stat or access outside a nested workspace', async () => {
  const touched: string[] = [];
  const { run, calls } = fixture({
    realpath: async path => path === cwd + '/link' ? '/repo/private' : path,
    stat: async path => { touched.push(path); return { isFile: () => true }; },
    access: async path => { touched.push(path); },
  }, { ...local, path: cwd });
  assert.equal((await run('open', 'link')).kind, 'error');
  assert.deepEqual(touched, []);
  assert.deepEqual(calls, []);
});

test('a root file named --staged is one path argument and a missing CLI has a clean label', async () => {
  const { run, calls } = fixture();
  assert.equal((await run('diff', { path: '../--staged' })).kind, 'success');
  assert.deepEqual(calls[0]?.[1], ['file', 'diff', '--path=--staged', '--worktree=' + local.address.worktree, '--focus']);
  const cli = fixture({ env: { TERM_PROGRAM: 'orca', ORCA_CLI_COMMAND: '/test\x1b[0m\u202e/orca' } }, absent);
  const result = await cli.run('open', 'file');
  assert.match(result.text, /ORCA_CLI_COMMAND/);
  assert.doesNotMatch(result.text, /[\x1b\u202e]/);
});

test('reject sibling worktrees and symlink escapes even for deleted diffs', async () => {
  const { calls, run } = fixture({
    realpath: async (path) => path.replace('/repo/src/link', '/repo-other'),
    lstat: async (path) => { if (path.endsWith('/gone')) throw absent; },
    stat: async (path) => {
      if (path.endsWith('/gone')) throw absent;
      return { isFile: () => true };
    },
    git: async () => ' D src/gone\0',
  });
  for (const action of ['open', 'diff'] as const) {
    for (const path of ['/repo-other/a', '../../repo-other/a', 'link/gone']) {
      assert.match((await run(action, path)).text, /Outside the current Orca worktree .*Orca panels only open files inside the current worktree/);
    }
  }
  assert.equal(calls.length, 0);
  await run('diff', 'gone');
  assert.deepEqual(calls.at(0)?.[1], ['file', 'diff', '--path=src/gone', '--worktree=' + local.address.worktree, '--focus']);
});

test('open requires an existing regular file', async () => {
  const { calls, run } = fixture({
    stat: async (path) => {
      if (path.endsWith('/missing')) throw absent;
      return { isFile: () => false };
    },
  });
  assert.match((await run('open', 'missing')).text, /File not found/);
  assert.match((await run('open', '.')).text, /Not a file/);
  assert.equal(calls.length, 0);
});

test('report CLI timeout, missing binary and concise stderr or stdout', async () => {
  for (const [fields, expected] of [
    [{ killed: true }, /timed out/],
    [{ code: 'ENOENT' }, /ORCA_CLI_COMMAND/],
    [{ code: 1, stderr: 'renderer_unavailable\n', stdout: 'unused' }, /renderer_unavailable$/],
    [{ code: 2, stderr: '', stdout: 'no changes' }, /no changes$/],
  ] as const) {
    const { run } = fixture({ execFile: async () => { throw Object.assign(new Error('exit'), fields); } });
    const result = await run('diff', 'a');
    assert.equal(result.kind, 'error');
    assert.match(result.text, expected);
  }
});

test('quoted flags and paths after -- are literal filenames', async () => {
  const { calls, run } = fixture();
  for (const input of ['"--focus"', "'--staged'", '-- -notes.md', '"-notes.md"']) {
    assert.equal((await run('diff', input)).kind, 'success');
    assert.deepEqual(calls.pop()?.[1], ['file', 'diff', '--path=src/' + input.replace(/^-- |['"]/g, ''), '--worktree=' + local.address.worktree, '--focus']);
  }
});

test('unverified workspaces never open a same-named file or diff', async () => {
  for (const workspace of [
    { ...local, path: '/other' }, { ...local, taskFolderRoot: '/other' },
    { ...local, hostId: 'remote' }, { ...local, address: { ...local.address, environment: 'remote' } },
    { ...local, id: 'abc::/other', repoId: 'abc', address: { ...local.address, worktree: 'id:abc::/other' } },
    { ...local, repoId: 'abc', address: { ...local.address, worktree: 'id:xyz::/repo' } },
    { ...local, id: 'folder:other', address: { ...local.address, worktree: 'id:folder:123' } },
    new Error('selector_not_found'), {},
  ]) {
    const { calls, run } = fixture({}, workspace);
    for (const action of ['open', 'diff'] as const) {
      assert.match((await run(action, 'a')).text, /Outside the current Orca worktree|Cannot verify/);
    }
    assert.deepEqual(calls, []);
  }
  for (const env of [{ ORCA_ENVIRONMENT: 'remote' }, { ORCA_PAIRING_CODE: 'paired' }]) {
    const { calls, probes, run } = fixture({ env: { TERM_PROGRAM: 'orca', ...env } });
    assert.match((await run('open', 'a')).text, /Cannot verify/);
    assert.equal(calls.length + probes.length, 0);
  }
});

test('verified aliases use the real root and CLI path errors are translated', async () => {
  const { calls, run } = fixture({ realpath: async p => p === '/alias' ? '/repo' : p }, { ...local, path: '/alias' });
  await run('open', 'a');
  assert.equal(calls[0]?.[1][2], '--path=src/a');
  for (const code of ['invalid_relative_path', 'selector_not_found']) {
    const cli = fixture({ execFile: async () => { throw new Error(code); } });
    assert.match((await cli.run('open', 'a')).text, /Outside the current Orca worktree/);
  }
});

test('picker actions preserve literal file names and apply staged only to diffs', async () => {
  const { calls, run } = fixture();
  const args = { path: '-a "file" --focus', staged: true, focus: false };
  assert.match((await run('open', args)).text, /Opened .* in Orca/);
  await run('diff', args);
  assert.deepEqual(calls.map(call => call[1]), [
    ['file', 'open', '--path=src/' + args.path, '--worktree=' + local.address.worktree, '--focus'],
    ['file', 'diff', '--path=src/' + args.path, '--worktree=' + local.address.worktree, '--staged', '--focus'],
  ]);
});

test('diff accepts quoted apostrophes and paths after the flag delimiter', () => {
  assert.equal(parseOrcaFile('diff', `"user's.txt"`)?.path, "user's.txt");
  assert.equal(parseOrcaFile('diff', '-- -weird.txt')?.path, '-weird.txt');
});

test('a different registered folder with the same filename cannot receive an open', async t => {
  const base = await mkdtemp(join(tmpdir(), 'orca-folders-'));
  t.after(() => rm(base, { recursive: true }));
  const here = join(base, 'here');
  const other = join(base, 'other');
  for (const dir of [here, other]) {
    await mkdir(dir);
    await writeFile(join(dir, 'same.txt'), dir);
  }
  const result = await runOrcaFile('open', 'same.txt', here, signal, {
    env: { TERM_PROGRAM: 'orca' }, access, lstat, stat, realpath, git: async () => assert.fail('non-Git'),
    probe: async () => ({ dirStatus: 'dir', repoStatus: 'not-git' }),
    execFile: async (_, argv) => {
      assert.deepEqual(argv, ['worktree', 'current', '--json']);
      const worktree = { hostId: 'local', path: other, address: { environment: 'local', worktree: 'folder:other' } };
      return { stdout: JSON.stringify({ ok: true, result: { worktree } }) };
    },
  });
  assert.match(result.text, /Outside the current Orca worktree/);
});

test('refuses relative paths and non-Orca executables before probing', async () => {
  for (const cmd of ['./orca', '/bin/sh', 'orca --debug']) {
    const { calls, probes, run } = fixture({ env: { ORCA_PANE_KEY: 'pane', ORCA_CLI_COMMAND: cmd } });
    assert.equal((await run('open', 'file')).kind, 'error');
    assert.deepEqual([...calls, ...probes], []);
  }
});

test('opening rechecks read permission and identity after resolving the Orca worktree', async () => {
  for (const action of ['open', 'diff'] as const) {
    for (const failure of ['denied', 'revoked', 'replaced', 'redirected']) {
      let inspected = false;
      const { run, calls, probes } = fixture({
        realpath: async path => inspected && failure === 'redirected' && path === cwd + '/file' ? '/repo/other' : path,
        stat: async () => ({ isFile: () => true, dev: 1, ino: inspected && failure === 'replaced' ? 2 : 1 }),
        access: async (path, mode) => {
          assert.equal(mode, 4);
          if (failure === 'denied' || (inspected && failure === 'revoked')) {
            throw Object.assign(new Error(path), { code: 'EACCES' });
          }
          inspected = true;
        },
      });
      assert.equal((await run(action, 'file')).kind, 'error', failure);
      assert.equal(probes.length, 1);
      assert.equal(calls.length, 0);
    }
  }
});

test('a missing file must be a deletion on the requested Git side', async () => {
  const { run, calls } = fixture({
    stat: async () => { throw absent; },
    lstat: async path => { if (path !== cwd) throw absent; },
    git: async (_, args) => args.at(-1)?.endsWith('/deleted') ? 'D  src/dir/deleted\0' : '',
  });
  assert.equal((await run('diff', { path: 'unknown' })).kind, 'error');
  assert.equal((await run('diff', { path: 'dir/deleted', staged: false })).kind, 'error');
  assert.equal((await run('diff', { path: 'dir/deleted', staged: true })).kind, 'success');
  assert.equal(calls.length, 1);
  assert.ok(calls[0]?.[1].includes('--staged'));
});

test('file diagnostics suppress echoed credentials and terminal controls', async () => {
  const sample = 'sample-secret';
  const { run } = fixture({ execFile: async () => { throw new Error(`\u001b[1mAuthorization: Bearer ${sample}`); } });
  const result = await run('open', 'file');
  assert.equal(result.kind, 'error');
  assert.doesNotMatch(result.text, /\x1b/);
  assert.ok(!result.text.includes(sample));
});
