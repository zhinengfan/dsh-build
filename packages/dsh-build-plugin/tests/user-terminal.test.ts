import assert from 'node:assert/strict';
import { PassThrough } from 'node:stream';
import { test } from 'node:test';
import { Context } from '@deepseek-ai/cordis';
import type { Agent } from '@deepseek-ai/dsh-agent';
import { testSession } from './helpers/session.js';
import { PresentationProjector } from '../src/projection.js';
import { TerminalController } from '@deepseek-ai/dsh-api-terminal-controller';
import { claimSubmission } from '../src/runtime/submission-receipt.js';
import type { RuntimeState } from '../src/runtime/state.js';
import { bindTestWindow } from './helpers/window.js';
import { UserTerminalBridge } from '../src/runtime/user-terminal.js';
import type { JsonValue, PresentationEvent } from '../src/types.js';

type Payload = Record<string, JsonValue>;
type Address = { sessionId: string; terminalId: string; attachmentId: string };
type ProviderHandle = Awaited<ReturnType<Context['subprocess']['spawnTerminal']>>;

function deferred<T>() {
  let fulfill: ((value: T) => void) | undefined;
  const promise = new Promise<T>(resolve => { fulfill = resolve; });
  return { promise, resolve: (value: T) => fulfill?.(value) };
}

function processHandle() {
  const output = new PassThrough();
  const exit = deferred<Awaited<ProviderHandle['done']>>();
  const firstWrite = deferred<void>();
  const writes: string[] = [];
  const sizes: Array<[number, number]> = [];
  let terminations = 0;
  function finish(code: number): void {
    output.end();
    exit.resolve({ exitCode: code, signal: null });
  }
  const handle: ProviderHandle = {
    pid: 123, output, done: exit.promise,
    async write(data) { writes.push(data); await firstWrite.promise; },
    async resize(cols, rows) { sizes.push([cols, rows]); },
    async inspectActivity() { return { state: 'idle', revision: 0 }; },
    async inspectForeground() { return undefined; },
    async signalForeground() { return 123; },
    async terminate() { terminations++; finish(0); },
  };
  return { handle, output, writes, sizes, firstWrite, finish, terminations: () => terminations };
}

async function fixture() {
  const ctx = new Context();
  const processes: Array<ReturnType<typeof processHandle>> = [];
  ctx.provide('subprocess', {
    terminalEnvironment: async () => ({ platform: 'posix', defaultShell: '/bin/bash' }),
    resolveExecutable: async (path: string) => path,
    spawnTerminal: async () => {
      const terminal = processHandle();
      processes.push(terminal);
      return terminal.handle;
    },
  } as never);
  // If user permission is accidentally routed through the Agent policy, fail.
  ctx.provide('sandboxPolicy', {
    resolve: () => { throw new Error('Agent sandbox policy was consulted'); },
  } as never);
  ctx.provide('workingDirectory', {
    get: () => '/tmp', ensure: async () => '/tmp',
  } as never);
  const controller = new TerminalController(ctx, {
    shellCandidates: ['bash'], maxTerminals: 2, maxAgentTerminals: 1, maxCols: 200,
    maxRows: 100, scrollback: 100, maxBufferedBytes: 100_000, maxInputBytes: 1000,
    disposeGraceMs: 100, unattendedTimeoutMs: 0, activityPollIntervalMs: 1000, cleanupRetryMs: 1000,
  });
  async function owner(id: string, origin?: 'subagent'): Promise<Agent> {
    let agent: Agent | undefined;
    const session = await testSession(ctx, id, { origin });
    await ctx.plugin(child => {
      agent = { id, ctx: child, session } as unknown as Agent;
    });
    assert.ok(agent);
    return agent;
  }
  const a = await owner('a');
  const b = await owner('b');
  const subagent = await owner('subagent', 'subagent');

  let current = a;
  const events: PresentationEvent[] = [];
  const bridge = new UserTerminalBridge(ctx, event => events.push(event), agent => agent === current);
  // Each source owns its receipt stream, including a hidden attachment.
  const sources = new Map([a, b, subagent].map(agent => {
    const state = { tuiReady: true, native: {
      pushEvents(batch: PresentationEvent[]) { events.push(...batch); },
    } } as unknown as RuntimeState;
    bindTestWindow(state, { handle: { agent } });
    return [agent, state];
  }));
  const open = (agent: Agent, submissionId: string, command = '', cols = 80) => {
    const action = { type: 'shell-execute' as const, submissionId, attempt: 1, command, sessionId: agent.id, cols, rows: 24 };
    const receipt = claimSubmission(sources.get(agent)!, action);
    if (receipt) bridge.open(agent, action, receipt);
  };
  const select = (agent: Agent): void => { bridge.hideFor(current); current = agent; };
  const snapshot = (id: string) => findEvent(events, 'user_terminal_snapshot', value => value.submissionId === id);
  return { ctx, a, b, subagent, bridge, processes, events, open, select, snapshot, controller };
}

function payload(event: PresentationEvent): Payload {
  assert.ok(event.payload !== null && typeof event.payload === 'object' && !Array.isArray(event.payload));
  return event.payload;
}

function address(event: PresentationEvent): Address {
  const { sessionId, terminalId, attachmentId } = payload(event);
  assert.equal(typeof sessionId, 'string');
  assert.equal(typeof terminalId, 'string');
  assert.equal(typeof attachmentId, 'string');
  return { sessionId: String(sessionId), terminalId: String(terminalId), attachmentId: String(attachmentId) };
}

async function until<T>(inspect: () => T | undefined): Promise<T> {
  const deadline = Date.now() + 3000;
  for (;;) {
    const value = inspect();
    if (value !== undefined) return value;
    if (Date.now() > deadline) throw new Error('Timed out waiting for terminal fixture');
    await new Promise(resolve => setTimeout(resolve, 5));
  }
}

function findEvent(
  events: PresentationEvent[], kind: PresentationEvent['kind'], matches: (value: Payload) => boolean,
): Promise<PresentationEvent> {
  return until(() => events.find(event => event.kind === kind && matches(payload(event))));
}

test('one official PTY write and receipt stay with the original attachment across a switch', async () => {
  const f = await fixture();
  try {
    f.open(f.a, 'submit-a', 'printf hello');
    const first = address(await f.snapshot('submit-a'));
    const processA = await until(() => f.processes[0]);
    await until(() => processA.writes[0]);
    assert.deepEqual(processA.writes, ['printf hello\r']);
    assert.equal(f.events.some(event => event.kind === 'shell-submit-accepted'), false);
    f.open(f.a, 'submit-a', 'duplicate must not run');

    f.select(f.b);
    f.open(f.b, 'open-b');
    const second = address(await f.snapshot('open-b'));
    const processB = await until(() => f.processes[1]);
    processB.firstWrite.resolve();
    assert.notEqual(first.terminalId, second.terminalId);
    processA.output.write('session-a-retained');
    processA.firstWrite.resolve();
    const receipt = await findEvent(f.events, 'shell-submit-accepted', value => value.submissionId === 'submit-a');
    assert.equal(receipt.sessionId, 'a');
    assert.deepEqual(address(receipt), first);
    assert.equal(f.events.some(event => event.kind === 'user_terminal_output' && payload(event).data === 'session-a-retained'), false);

    f.select(f.a);
    f.open(f.a, 'reopen-a', '', 94);
    const resumed = await f.snapshot('reopen-a');
    const current = address(resumed);
    assert.equal(current.terminalId, first.terminalId);
    assert.notEqual(current.attachmentId, first.attachmentId);
    assert.match(String(payload(resumed).screen), /session-a-retained/);
    await until(() => processA.sizes[0]);
    assert.deepEqual(processA.sizes, [[94, 24]]);

    f.bridge.act(f.a, { type: 'user-terminal-detach', ...first });
    f.bridge.act(f.a, { type: 'user-terminal-input', ...first, data: 'wrong' });
    f.bridge.act(f.b, { type: 'user-terminal-input', ...current, data: 'wrong' });
    f.bridge.act(f.a, { type: 'user-terminal-input', ...current, data: '\x03' });
    await until(() => processA.writes[1]);
    assert.deepEqual(processA.writes, ['printf hello\r', '\x03']);
    assert.deepEqual(processB.writes, []);
    assert.equal(f.processes.length, 2);

    processA.finish(7);
    await findEvent(f.events, 'user_terminal_state', value => value.terminalId === current.terminalId && value.exitCode === 7);
    f.open(f.a, 'fresh-a');
    assert.notEqual(address(await f.snapshot('fresh-a')).terminalId, first.terminalId);
    assert.deepEqual(processA.writes, ['printf hello\r', '\x03']);
  } finally {
    for (const process of f.processes) process.firstWrite.resolve();
    await f.bridge.dispose();
    await f.ctx.fiber.dispose();
  }
  assert.deepEqual(f.processes.slice(1).map(process => process.terminations()), [1, 1]);
});

test('only a successful user terminal write records recall in its source session', async () => {
  const f = await fixture();
  try {
    const command = "  printf '%s' 'terminal history'";
    f.open(f.a, 'record-a', command);
    await f.snapshot('record-a');
    const process = f.processes[0]!;
    await until(() => process.writes[0]);
    assert.deepEqual(f.a.session.snapshotEvents(), []);
    f.select(f.b);
    process.firstWrite.resolve();
    await findEvent(f.events, 'shell-submit-accepted', value => value.submissionId === 'record-a');
    const recorded = f.a.session.snapshotEvents();
    assert.deepEqual(recorded.map(event => event.type), ['command/run', 'command/done']);
    assert.equal(f.a.session.deriveMessages().length, 0);
    assert.deepEqual(f.b.session.snapshotEvents(), []);
    const [recalled] = new PresentationProjector(f.a.id).fold(recorded);
    assert.equal(recalled?.kind, 'shell_prompt');
    assert.equal(recalled?.sessionId, f.a.id);
    assert.equal((recalled?.payload as Payload).args, command);

    f.open(f.b, 'too-large', 'x'.repeat(1001));
    await findEvent(f.events, 'shell-submit-rejected', value => value.submissionId === 'too-large');
    assert.deepEqual(f.b.session.snapshotEvents(), []);
  } finally {
    for (const process of f.processes) process.firstWrite.resolve();
    await f.bridge.dispose();
    await f.ctx.fiber.dispose();
  }
});

test('detach drains typed input and separately observes the background process exiting', async () => {
  const f = await fixture();
  try {
    f.open(f.a, 'open-a');
    const first = address(await f.snapshot('open-a'));
    const process = f.processes[0]!;
    f.bridge.act(f.a, { type: 'user-terminal-input', ...first, data: 'exit\r' });
    f.bridge.act(f.a, { type: 'user-terminal-detach', ...first });
    await until(() => process.writes[0]);
    assert.deepEqual(process.writes, ['exit\r']);
    process.firstWrite.resolve();
    process.finish(0);
    await findEvent(f.events, 'user_terminal_state', value => value.terminalId === first.terminalId && value.state === 'exited');
    f.open(f.a, 'fresh-a');
    assert.notEqual(address(await f.snapshot('fresh-a')).terminalId, first.terminalId);
  } finally {
    for (const process of f.processes) process.firstWrite.resolve();
    await f.bridge.dispose();
    await f.ctx.fiber.dispose();
  }
});

test('a user terminal belongs only to its opening session and closes with its agent', async () => {
  const f = await fixture();
  try {
    f.open(f.a, 'open-for-read');
    const { terminalId } = address(await f.snapshot('open-for-read'));
    const terminal = f.controller.list(f.a.id).find(info => info.id === terminalId);
    assert.ok(terminal);
    assert.equal(f.bridge.owns(terminal, f.a.session), true);
    assert.equal(f.bridge.owns(terminal, f.b.session), false);
    assert.deepEqual(f.controller.list(f.b.id), []);
    await f.a.ctx.fiber.dispose();
    assert.deepEqual(f.controller.list(f.a.id), []);
    assert.equal(f.processes[0]?.terminations(), 1);
  } finally {
    await f.bridge.dispose();
    await f.ctx.fiber.dispose();
  }
});

test('terminal setup errors are sanitized before recording rejection', async t => {
  const f = await fixture();
  try {
    t.mock.method(f.controller, 'environment', () => { throw new Error('token=hidden-fixture\u202e\x9d'); });
    f.open(f.a, 'invalid-terminal');
    const rejected = await findEvent(f.events, 'shell-submit-rejected', value => value.submissionId === 'invalid-terminal');
    assert.ok(payload(rejected).reason);
    assert.doesNotMatch(JSON.stringify(f.events), /[\x9d\u202e]|hidden-fixture/);
  } finally {
    await f.bridge.dispose();
    await f.ctx.fiber.dispose();
  }
});
