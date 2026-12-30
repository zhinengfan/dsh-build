// The parent sets the umask before Node starts. Exercise the installed
// standard preset and the host's other publication paths on the same volume.
import assert from 'node:assert/strict';
import * as fs from 'node:fs/promises';
import path from 'node:path';
import { pathToFileURL } from 'node:url';

const [cli, profile, expected] = process.argv.slice(2);
const fromHost = name => import(import.meta.resolve('@deepseek-ai/dsh' + name, pathToFileURL(cli).href));
const { runProfile } = await fromHost('/profile-boot');
const { createLaunchEnvironmentSnapshot } = await fromHost('-launch-environment');
const { fileOperation } = await fromHost('-util-file-operations');
const cwd = process.cwd();
const mask = process.umask();
const installed = path.join(process.env.DSH_HOME, 'profiles', profile, 'node_modules/@dsh-build/tui/lib/runtime');
const runtime = file => import(pathToFileURL(path.join(installed, file)).href);
const textMode = Number.parseInt(expected, 8);
const mode = async file => (await fs.stat(file)).mode & 0o777;
const overlay = path.join(cwd, 'test.patch.yml');
await fs.writeFile(overlay, '- id: dsh-build\n  disabled: true\n- id: session-title-llm\n  disabled: true\n',
  { flag: 'wx', mode: 0o600 });
const { ctx, shutdown } = await runProfile({
  profile, patchFiles: [overlay], args: [],
  environment: createLaunchEnvironmentSnapshot([{ source: 'process', values: process.env }]),
});
let passed = false;
try {
  const handle = await ctx.agents.create({
    sessionId: 'publication-modes',
    meta: { cwd, agentPreset: 'standard' },
    agentOptions: { provider: 'local', model: 'offline' },
    setup: async scope => { await ctx.agentPresets.mount(scope, 'standard'); },
  });
  try {
    const { agent } = handle;
    assert.equal(ctx.agentPresets.composedPreset(agent.ctx), 'standard');
    async function invoke(name, args) {
      const { results } = await ctx.tools.execute({
        agent, signal: AbortSignal.timeout(10_000),
        calls: [{ type: 'tool-call', id: name, name, arguments: JSON.stringify(args) }],
      });
      assert.equal(results.length, 1);
      assert.equal(results[0].result.isError, false, JSON.stringify(results[0]));
    }
    await invoke('write', { file_path: 'written.txt', content: 'new text' });
    await invoke('apply_patch', { input: '*** Begin Patch\n*** Add File: added.txt\n+new text\n*** End Patch' });
    assert.equal(await mode('written.txt'), textMode);
    assert.equal(await mode('added.txt'), textMode);
  } finally {
    await handle.dispose();
  }

  const run = request => fileOperation(request, { fs, path, platform: process.platform, cwd });
  const create = { kind: 'createIfAbsent' };
  const target = file => ctx.fs.resolve(file, { cwd });
  const direct = await target('direct.txt');
  await ctx.fs.writeText(direct, 'text', create);
  assert.equal(await mode('direct.txt'), textMode);
  await ctx.fs.writeBytes(await target('direct.bin'), Uint8Array.of(0, 1), create);
  assert.equal(await mode('direct.bin'), 0o600);
  const executable = await target('executable');
  await fs.writeFile('executable', 'first', { flag: 'wx', mode: 0o751 });
  await fs.chmod('executable', 0o751);
  const replacement = await ctx.fs.writeText(executable, 'replacement');
  assert.equal(await mode('executable'), 0o751);
  const moved = await ctx.fs.moveFile(executable, await target('executable-moved'), {
    expectedSource: { version: replacement.version }, expectedDestination: create,
  });
  assert.equal(moved.sourceDeleted, true);
  assert.equal(await mode('executable-moved'), 0o751);
  assert.equal(await fs.readFile('executable-moved', 'utf8'), 'replacement');

  const write = (file, content, expected) => run({
    op: 'write', path: path.resolve(file), display: file, content, expected, basisMaxBytes: 0,
  });
  await write('guarded', 'first', create);
  assert.equal(await mode('guarded'), textMode);
  await assert.rejects(write('guarded', 'second', create), { code: 'FS_NOT_OBSERVED' });
  assert.equal(await fs.readFile('guarded', 'utf8'), 'first');
  await write('bytes', Uint8Array.of(0, 1), create);
  assert.equal(await mode('bytes'), 0o600);
  await fs.chmod('guarded', 0o751);
  const { version } = await write('guarded', 'replacement');
  assert.equal(await mode('guarded'), 0o751);
  await run({
    op: 'move', source: path.resolve('guarded'), sourceDisplay: 'guarded', sourceVersion: version,
    destination: path.resolve('moved'), destinationDisplay: 'moved', content: 'replacement',
    crlf: false, expected: create, basisMaxBytes: 0,
  });
  assert.equal(await mode('moved'), 0o751);
  await assert.rejects(fs.stat('guarded'), { code: 'ENOENT' });
  // Force the installed plugin's local fallback without touching the user's clipboard.
  const { copyTextForUser } = await runtime('clipboard.js');
  const copy = await copyTextForUser('private selection', { tempDir: cwd, run: async () => false });
  assert.equal(copy.kind, 'file');
  assert.equal(await mode(path.dirname(copy.path)), 0o700);
  assert.equal(await mode(copy.path), 0o600);
  assert.equal(await fs.readFile(copy.path, 'utf8'), 'private selection');

  const { ViewportCheckpointStore } = await runtime('resume-viewport.js');
  const cache = path.join(cwd, 'private-cache');
  const store = await ViewportCheckpointStore.open(cache);
  const frame = { kind: 'assistant_message', seq: 1, payload: { content: 'private preview' } };
  await store.write('session', 'physical', 'presenter', [frame]);
  assert.deepEqual((await store.read('session', 'physical', 'presenter'))?.frames, [frame]);
  const entries = await fs.readdir(cache);
  assert.equal(entries.length, 1);
  assert.equal(await mode(cache), 0o700);
  assert.equal(await mode(path.join(cache, entries[0])), 0o600);
  assert.equal(process.umask(), mask);
  passed = true;
} finally {
  await shutdown.shutdown(passed ? 0 : 1);
}
