import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync, mkdtempSync, realpathSync, rmSync, writeFileSync, symlinkSync, mkdirSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Context, type Logger } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { PresentationEvent } from '../src/types.js';
import { sessionDiffPreview, diffPickerAction, listDiffEntries, readDiffPreview, runDiffCommand } from '../src/runtime/diff-catalog.js';
import { cancelChangePreviews, changePreview, installTurnChanges, turnChanges } from '../src/runtime/turn-changes.js';
import { queryFileReferences } from '../src/pickers.js';
import { testSession } from './helpers/session.js';

function fixture(t: TestContext) {
  const cwd = realpathSync(mkdtempSync(join(tmpdir(), 'diff-catalog-')));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  const git = (...args: string[]) => execFileSync('git', args, { cwd });
  const write = (path: string, data: string | Buffer) => writeFileSync(join(cwd, path), data);
  git('init', '-q');
  for (const path of ['a.txt', 'z file.txt', 'gone', 'rename', '.env.local', 'bin', 'large']) write(path, path + '\n');
  git('add', '.');
  git('-c', 'user.name=test', '-c', 'user.email=test@example.org', '-c', 'commit.gpgsign=false', 'commit', '-qm', 'initial');
  write('a.txt', 'staged\n');
  git('add', 'a.txt');
  git('mv', 'rename', 'new name');
  write('a.txt', 'unstaged\nextra\n');
  write('z file.txt', 'changed\n');
  rmSync(join(cwd, 'gone'));
  write('unknown\tfile', 'new');
  return { cwd, write, git };
}

test('session files pinned once, raw paths, nested cwd, staged and unstaged counts', async t => {
  const { cwd } = fixture(t);
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const session = await testSession(ctx, 'catalog');
  const alias = join(cwd, '.git', 'alias');
  symlinkSync(cwd, alias);
  ctx.provide('workspaceChanges', {
    summary: () => ({ cwd: alias, turn: 1, total: 1, added: 9, deleted: 0,
      files: [{ path: 'z file.txt', display: 'label', added: 9, deleted: 0 }] }),
    diff: async () => undefined,
  });
  installTurnChanges(ctx);
  const marker = session.append('workspace/changes', { turn: 1 });
  ctx.emit('session/event', session, marker);
  assert.equal(turnChanges(session, [marker], 1, [])?.files[0]?.path, 'z file.txt');
  mkdirSync(join(cwd, 'nested'));
  const { entries } = await listDiffEntries(session, join(cwd, 'nested'));
  assert.equal(entries[0]?.path, join(cwd, 'z file.txt'));
  assert.deepEqual(entries.map(e => [e.display, e.status, e.source, e.added, e.deleted]), [
    ['../z file.txt', 'M', 'session', 1, 1], ['../a.txt', 'M', 'git', 2, 1],
    ['../gone', 'D', 'git', 0, 1], ['../new name', 'R', 'git', 0, 0], ['../unknown�file', '?', 'git', 0, 0],
  ]);
  assert.equal(entries.at(-1)?.path, join(cwd, 'unknown\tfile'));
  const staged = await listDiffEntries(session, cwd, true);
  assert.deepEqual(staged.entries.map(e => [e.path, e.status]), [['a.txt', 'M'], ['new name', 'R']]);
  assert.equal(staged.entries[1]?.added, 0);
  assert.ok((await readDiffPreview(cwd, 'a.txt', true)).includes('+staged'));
  assert.ok((await readDiffPreview(cwd, 'gone', false)).includes('-gone'));
});

test('bounded literal preview refuses secrets, binary, oversized, links and traversal', async t => {
  const { cwd, write } = fixture(t);
  write('a.txt', ('x'.repeat(200) + '\n').repeat(22));
  write('z file.txt', '{"api_key": "hidden"}\n');
  write('.env.local', 'hidden');
  write('bin', Buffer.from([0, 1]));
  write('large', Buffer.alloc(2 ** 21 + 1, 65));
  symlinkSync('../outside', join(cwd, 'link'));
  const lines = await readDiffPreview(cwd, 'a.txt', false);
  assert.equal(lines.length, 12);
  assert.ok(lines.every(line => line.length <= 160));
  for (const path of ['*', '../outside', '.env.local', 'z file.txt', 'bin', 'large', 'link']) {
    assert.deepEqual(await readDiffPreview(cwd, path, false), [], path);
  }
  const { entries } = await listDiffEntries({}, cwd);
  assert.equal(entries.find(e => e.path === 'large')?.oversized, true);
  assert.equal(entries.find(e => e.path === 'bin')?.binary, true);
});

test('ambiguous picker, staged refresh, cancellation and close reject stale work', async t => {
  const { cwd } = fixture(t);
  const session = {};
  const events: PresentationEvent[] = [];
  const push = (event: PresentationEvent) => events.push(event);
  assert.deepEqual(await runDiffCommand(session, cwd, 'TXT', push), { kind: 'success' });
  assert.equal(events[0]?.kind, 'diff_picker');
  assert.equal((events[0]?.payload as { initialQuery: string }).initialQuery, 'TXT');
  await diffPickerAction(session, cwd, { type: 'diff-picker', scope: 'refresh', revision: 2, values: { staged: true } }, push);
  assert.equal((events[1]?.payload as { staged: boolean }).staged, true);
  const preview = (requestId: string) => diffPickerAction(session, cwd,
    { type: 'diff-picker', scope: 'preview', text: 'a.txt', requestId }, push);
  await Promise.all([preview('old'), preview('new'), diffPickerAction(session, cwd,
    { type: 'diff-picker', scope: 'cancel', requestId: 'old' }, push)]);
  assert.equal(events[2]?.kind, 'diff_preview');
  assert.equal((events[2]?.payload as { requestId: string }).requestId, 'new');
  await Promise.all([diffPickerAction(session, cwd,
    { type: 'diff-picker', scope: 'refresh', revision: 3, values: { staged: false } }, push), preview('close'),
    diffPickerAction(session, cwd, { type: 'diff-picker', scope: 'close' }, push)]);
  assert.equal(events.length, 3);
  await runDiffCommand(session, cwd, '', push);
  assert.equal((events[3]?.payload as { revision: number }).revision, 4);
});

test('diff-path prefers changes, deduplicates paths and never queries sessions', async t => {
  const { cwd, write, git } = fixture(t);
  write('new.txt', 'added\n');
  git('add', 'new.txt');
  const entry = (await listDiffEntries({}, cwd)).entries.find(row => row.path === 'new.txt');
  assert.equal(entry?.staged, true);
  assert.equal(entry?.added, 1);
  assert.ok((await readDiffPreview(cwd, 'new.txt', true)).includes('+added'));
  const ctx = { get(name: string) {
    if (name === 'workingDirectory') return { get: () => cwd };
    assert.equal(name, 'fileReferences');
    return { list: async () => ['new.txt', 'also.txt'].map(path => ({ kind: 'file', path })) };
  } } as unknown as Context;
  const event = await new Promise<PresentationEvent>(deliver => queryFileReferences(ctx, {} as Logger,
    { session: {} } as Agent, 'NEW.TXT', 3, 'diff-path', new AbortController().signal, deliver));
  assert.deepEqual(event.payload, { revision: 3, query: 'NEW.TXT', candidates: [
    { kind: 'file', path: 'new.txt', badge: 'A +1 -0' }, { kind: 'file', path: 'also.txt' },
  ] });
});

function localOrca(cwd: string, cli = join(cwd, '.git', 'orca')) {
  const worktree = { path: cwd, hostId: 'local', address: { environment: 'local', worktree: 'identity:wt2:local:test' } };
  writeFileSync(cli, `#!/bin/sh
if [ "$1" = worktree ]; then
  echo '${JSON.stringify({ ok: true, result: { worktree } })}'
else
  printf '%s\n' "$@" > args
fi
`, { mode: 0o755 });
  return { ...process.env, TERM_PROGRAM: 'Orca', ORCA_CLI_COMMAND: cli, ORCA_WORKTREE_ID: '', ORCA_ENVIRONMENT: '', ORCA_PAIRING_CODE: '' };
}

test('bare diff shows the picker, exact, deleted and unique matches focus their diff directly', async t => {
  const { cwd } = fixture(t);
  const events: PresentationEvent[] = [];
  const session = {};
  const run = (input: string) => runDiffCommand(session, cwd, input, event => events.push(event));
  assert.deepEqual(await run(''), { kind: 'success' });
  assert.equal(events[0]?.kind, 'diff_picker');
  const env = process.env;
  process.env = localOrca(cwd);
  try {
    for (const input of ['a.txt --staged', 'gone', 'Z']) {
      const result = await run(input);
      assert.equal(result.kind, 'success');
      assert.ok('text' in result && result.text.includes(input === 'Z' ? 'z file.txt' : input.split(' ')[0]!));
      assert.deepEqual(readFileSync(join(cwd, 'args'), 'utf8').trim().split('\n'), [
        'file', 'diff', '--path', input === 'Z' ? 'z file.txt' : input.split(' ')[0],
        '--worktree', 'identity:wt2:local:test', ...(input.includes('--staged') ? ['--staged'] : []), '--focus',
      ]);
    }
    assert.equal((await run('no-match')).kind, 'error');
    assert.equal(events.length, 1);
  } finally {
    process.env = env;
  }
});

test('direct /diff opens an existing file only on confirmed non-Git, never on Git discovery errors', async t => {
  const cwd = realpathSync(mkdtempSync(join(tmpdir(), 'diff-folder-')));
  t.after(() => rmSync(cwd, { recursive: true, force: true }));
  writeFileSync(join(cwd, 'result.md'), 'report');
  const env = process.env;
  process.env = localOrca(cwd, join(cwd, 'orca'));
  try {
    const run = () => runDiffCommand({}, cwd, 'result.md --staged', () => assert.fail('unexpected picker'));
    assert.equal((await run()).kind, 'success');
    const args = join(cwd, 'args');
    assert.deepEqual(readFileSync(args, 'utf8').trim().split('\n'), [
      'file', 'open', '--path', 'result.md', '--worktree', 'identity:wt2:local:test', '--focus',
    ]);
    rmSync(args);
    writeFileSync(join(cwd, '.git'), 'gitdir: missing-git-dir\n');
    assert.equal((await run()).kind, 'error');
    assert.throws(() => readFileSync(args), { code: 'ENOENT' });
  } finally {
    process.env = env;
  }
});

test('untracked previews require safe, bounded, non-ignored text', async t => {
  const { cwd, write } = fixture(t);
  write('safe', 'one\ntwo\n');
  write('binary', Buffer.from([65, 0]));
  write('.env', 'hidden');
  write('sensitive', 'password=hidden');
  write('big', Buffer.alloc(256 * 1024 + 1, 65));
  write('.gitignore', 'ignored\n');
  write('ignored', 'ignored');
  const { entries } = await listDiffEntries({}, cwd);
  assert.equal(entries.find(row => row.path === 'safe')?.previewable, true);
  assert.deepEqual(await readDiffPreview(cwd, 'safe', false), ['A  @@ -0,0 +1,2 @@', '+one', '+two']);
  assert.deepEqual(await readDiffPreview(cwd, 'safe', true), []);
  for (const path of ['binary', '.env', 'sensitive', 'big', 'ignored']) {
    assert.ok(!entries.find(row => row.path === path)?.previewable);
    assert.deepEqual(await readDiffPreview(cwd, path, false), []);
  }
});

test('a directory filters the picker even with a single matching file', async t => {
  const { cwd, write } = fixture(t);
  mkdirSync(join(cwd, 'src'));
  write('src/one', 'one');
  const events: PresentationEvent[] = [];
  await runDiffCommand({}, cwd, 'src', event => events.push(event));
  assert.equal(events[0]?.kind, 'diff_picker');
  assert.equal((events[0]?.payload as { initialQuery: string }).initialQuery, 'src');
});

test('opening an exact staged-only completion passes --staged to Orca', async t => {
  const { cwd, write, git } = fixture(t);
  write('new.txt', 'added\n');
  git('add', 'new.txt');
  const env = process.env;
  process.env = localOrca(cwd);
  try {
    for (const path of ['new.txt', 'a.txt']) {
      const result = await runDiffCommand({}, cwd, path, () => assert.fail('unexpected picker'));
      assert.equal(result.kind, 'success');
      assert.equal(readFileSync(join(cwd, 'args'), 'utf8').split('\n').includes('--staged'), path === 'new.txt');
    }
  } finally {
    process.env = env;
  }
});

test('delivered files without a recorder share preview safety, bounds and cancellation', async t => {
  const { cwd, write, git } = fixture(t);
  const ctx = new Context();
  t.after(() => ctx.fiber.dispose());
  const session = await testSession(ctx, 'delivery');
  write('a.txt', 'changed\n'.repeat(22));
  write('bin', Buffer.from([0, 1]));
  write('secret.txt', 'SECRET_TOKEN=private');
  const replies: string[][] = [];
  const request = (path: string, scope: 'open' | 'cancel' = 'open') => changePreview(session, {
    type: 'change-preview', requestId: 'delivery', scope, values: { path, turn: 1 },
  }, lines => replies.push(lines), (file, signal) => sessionDiffPreview(session, cwd, file, 'auto', signal));
  await request('a.txt');
  const lines = replies.pop();
  assert.equal(lines?.length, 9);
  assert.match(lines?.[0] ?? '', /^@@/);
  write('staged.txt', 'staged only\n');
  git('add', 'staged.txt');
  await request('staged.txt');
  assert.ok(replies.pop()?.includes('+staged only'));
  for (const path of ['bin', 'secret.txt', '.env.local', '../outside', 'large']) {
    await request(path);
    assert.deepEqual(replies.pop(), []);
  }
  const pending = request('a.txt');
  await request('a.txt', 'cancel');
  await pending;
  const switching = request('a.txt');
  cancelChangePreviews(session);
  await switching;
  assert.deepEqual(replies, []);
});
