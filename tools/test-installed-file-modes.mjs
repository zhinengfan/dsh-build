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
  assert.equal(process.umask(), mask);
  passed = true;
} finally {
  await shutdown.shutdown(passed ? 0 : 1);
}
