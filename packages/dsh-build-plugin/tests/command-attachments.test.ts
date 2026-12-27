import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mkdtemp, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import type { AttachmentStore } from '@deepseek-ai/dsh-attachment';
import CommandRuntime, { CommandDefinitionId } from '@deepseek-ai/dsh-commands';
import type { CommandDescriptor, CommandSubmitAttachment } from '@deepseek-ai/dsh-commands/types';
import { SessionId } from '@deepseek-ai/dsh-session';
import { testSession } from './helpers/session.js';
import { CommandBridge, type CommandRuntimeLike } from '../src/commands.js';
import { setUiLocale, uiLocale } from '../src/i18n.js';
import { beginCommandFiles, commandImage, installCommandFileReceipts, saveSelectedFile, withCommandSubmission } from '../src/runtime/command-attachments.js';

const officialPlan = CommandDefinitionId('@deepseek-ai/dsh-plan-mode');

test('Chinese aliases use only an effective builtin and leave exact registrations and arguments alone', async () => {
  const bridge = new CommandBridge(() => {}, () => {});
  const agent = { id: SessionId('test') } as Agent;
  let descriptors: readonly CommandDescriptor[] = [
    { name: 'plan', definitionId: officialPlan, description: 'Official plan' },
  ];
  const calls: string[] = [];
  const commands: CommandRuntimeLike = {
    list: () => descriptors,
    register: () => () => {},
    execute: async (_agent, line) => {
      calls.push(line);
      return { result: { kind: 'success' } };
    },
  };
  await bridge.execute({ commands }, agent, '/计划\t文字  ');
  assert.deepEqual(calls, ['/plan\t文字  ']);
  descriptors = [{ name: 'plan', description: 'Scoped third party' }];
  assert.deepEqual(await bridge.execute({ commands }, agent, '/计划 x'), { kind: 'unknown' });
  await bridge.execute({ commands }, agent, '/plan x');
  assert.deepEqual(calls, ['/plan\t文字  ', '/plan x']);
});

test('official executor resolves one file receipt on its live Session and preserves grammar refusals', async t => {
  const locale = uiLocale();
  t.after(() => setUiLocale(locale));
  setUiLocale('en');
  const ctx = new Context();
  const cwd = await mkdtemp(join(tmpdir(), 'dsh-command-file-'));
  try {
    const source = await testSession(ctx, 'source');
    await ctx.plugin(CommandRuntime);
    const child = await testSession(ctx, 'child', { origin: 'subagent', parentSession: source.id, cwd });
    const agent = { session: child, id: child.id, ctx } as Agent;
    const root = { session: source, id: source.id, ctx } as Agent;
    const content = Buffer.from('verbatim\nfixture\0');
    await writeFile(join(cwd, 'draft.txt'), content);
    await symlink(join(cwd, 'draft.txt'), join(cwd, 'link.txt'));
    const saved: Buffer[] = [];
    const ref = { attachmentId: 'fixture', name: 'draft.txt', bytes: content.length };
    ctx.provide('attachments', {
      saveFileStream: async ({ data }: { data: AsyncIterable<Uint8Array> }) => {
        const chunks: Uint8Array[] = [];
        for await (const bytes of data) chunks.push(bytes);
        saved.push(Buffer.concat(chunks));
        return ref;
      },
    } as unknown as AttachmentStore);
    ctx.provide('workingDirectory', { ensure: () => Promise.resolve(cwd) });
    ctx.provide('fileReferences', {
      list: () => Promise.resolve([
        { path: 'draft.txt', kind: 'file' }, { path: 'link.txt', kind: 'file' },
      ]),
    });
    let owner!: Context;
    const registration = ctx.plugin(inner => {
      owner = inner;
      installCommandFileReceipts(inner);
    });
    await registration;
    assert.throws(() => ctx.commands.registerFileReceiptResolver(() => undefined), /already registered/);
    const signal = new AbortController().signal;
    const file = await saveSelectedFile(ctx, agent, { path: 'draft.txt', order: 1 }, signal, () => true);
    assert.deepEqual(saved, [content]);
    await assert.rejects(saveSelectedFile(ctx, agent, { path: 'link.txt', order: 2 }, signal, () => true));
    await assert.rejects(saveSelectedFile(ctx, agent, { path: '../draft.txt', order: 3 }, signal, () => true));
    const seen: string[] = [];
    ctx.commands.register({
      name: 'plan', definitionId: officialPlan, description: 'Fixture plan',
      input: { hint: 'prompt', attachments: true },
      handler({ agent, rawInput, attachments }) {
        seen.push(agent.session.id);
        assert.deepEqual(attachments, [{ type: 'file', attachment: file }]);
        return rawInput.trim() === 'off'
          ? { kind: 'error', text: 'off rejects attachments' } : { kind: 'success' };
      },
    });
    const bridge = new CommandBridge(() => {}, () => {});
    const commands = ctx.commands;
    let live = true;
    const staged = beginCommandFiles(owner, child, 'submit-child', () => live);
    const receipt = staged.stage(file);
    const attachments = async (): Promise<readonly CommandSubmitAttachment[]> => [receipt];
    const execute = (owner: Agent, id: string, line: string) =>
      withCommandSubmission(owner.session, id, () => bridge.execute({ commands }, owner, line, attachments));
    const foreign = await execute(root, 'submit-child', '/计划 fixture');
    assert.equal(foreign.kind, 'executed');
    assert.equal(foreign.outcome, 'error');
    const wrongSubmit = await execute(agent, 'other-submit', '/计划 fixture');
    assert.equal(wrongSubmit.kind, 'executed');
    assert.equal(wrongSubmit.outcome, 'error');
    assert.deepEqual(await execute(agent, 'submit-child', '/计划 off'), {
      kind: 'executed', outcome: 'error', text: 'Remove attachments before leaving plan mode',
    });
    assert.deepEqual(await execute(agent, 'submit-child', '/计划 fixture'), {
      kind: 'executed', outcome: 'success',
    });
    live = false;
    const expired = await execute(agent, 'submit-child', '/计划 fixture');
    assert.equal(expired.kind, 'executed');
    assert.equal(expired.outcome, 'error');
    staged.dispose();
    assert.deepEqual(seen, [child.id, child.id]);
    assert.deepEqual(child.snapshotEvents().filter(event => event.type === 'command/run').map(event => event.data.name),
      ['plan', 'plan', 'plan', 'plan']);
    await registration.dispose();
    assert.throws(() => beginCommandFiles(owner, child, 'disposed', () => true));
    ctx.commands.registerFileReceiptResolver(() => undefined)();
    assert.equal(commandImage({ mediaType: 'image/png', data: 'eA==' }).type, 'image');
  } finally {
    await ctx.fiber.dispose();
    await rm(cwd, { recursive: true, force: true });
  }
});
