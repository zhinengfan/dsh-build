import assert from 'node:assert/strict';
import test from 'node:test';
import type { Context } from '@deepseek-ai/cordis';
import type Manager from '@deepseek-ai/dsh-mcp-manager';
import type { McpManagedServerView as View } from '@deepseek-ai/dsh-mcp-manager';
import { McpDiagnostics } from '../src/runtime/mcp-diagnostics.js';
import type { RuntimeState } from '../src/runtime/state.js';
import { setUiLocale } from '../src/i18n.js';
import type { PresentationEvent } from '../src/types.js';

type Result = Awaited<ReturnType<Manager['probe']>>;
const tick = () => new Promise<void>((r) => setImmediate(r));
const ok = {
  ok: true,
  toolNames: [],
  durationMs: 4,
  truncated: false,
  closeConfirmed: true,
} satisfies Result;
const failed = {
  state: 'failed',
  reason: 'reconnect-disabled',
  lastError: 'ECONNREFUSED https://' + ['hidden', 'pass'].join(':') + '@example/test?token=zz',
} as const;
const row = (name: string, status: View['status'] = failed): View => ({ name, status, configured: true });

function setup(initial: View[], opts: { absent?: boolean; throws?: boolean } = {}) {
  setUiLocale('en');
  let servers = initial;
  const configs: Record<string, unknown> = {};
  let wake = () => {};
  let watchSignal: AbortSignal | undefined;
  const probes: Array<{ name: string; signal: AbortSignal; resolve(result: Result): void }> = [];
  const restarts: string[] = [];
  const events: PresentationEvent[] = [];
  const manager = {
    config: { servers: { get: () => configs } },
    list() {
      if (opts.throws) throw new Error(['Bearer', 'PRIVATE'].join(' '));
      return servers;
    },
    async *watch(signal: AbortSignal) {
      watchSignal = signal;
      while (!signal.aborted) {
        await new Promise<void>((r) => {
          wake = r;
          signal.addEventListener('abort', r.bind(null, undefined), { once: true });
        });
        if (!signal.aborted) yield servers;
      }
    },
    probe(name: string, options: { signal: AbortSignal }) {
      assert.deepEqual(Object.keys(options), ['signal']);
      return new Promise<Result>((resolve) => probes.push({ name, signal: options.signal, resolve }));
    },
    restart: async (name: string) => {
      restarts.push(name);
    },
  };
  const ctx = {
    get: (key: string) =>
      key === 'profileContext'
        ? { patchPath: '/fixture/test/cordis.patch.yml' }
        : opts.absent
          ? undefined
          : manager,
  };
  const state = {
    tuiReady: true,
    activeSessionId: 'session-test',
    native: {
      pushEvents(batch: PresentationEvent[]) {
        events.push(...batch);
      },
    },
  };
  const panel = new McpDiagnostics(ctx as unknown as Context, state as unknown as RuntimeState);
  function snapshot() {
    return events.at(-1)!.payload as {
      rows: Array<{
        name: string;
        revision: number;
        label: string;
        reason: string;
        summary: string;
        next: string;
        detail: string;
        probe: boolean;
        restart: boolean;
      }>;
      issue: string;
    };
  }
  function apply(scope: 'restart' | 'probe', name: string) {
    panel.action({
      type: 'mcp',
      scope,
      text: name,
      revision: snapshot().rows.find((r) => r.name === name)?.revision,
    });
  }
  panel.open();
  return {
    panel,
    probes,
    restarts,
    events,
    snapshot,
    apply,
    configs,
    signal: () => watchSignal,
    update: async (values: View[]) => {
      servers = values;
      wake();
      await tick();
    },
  };
}

test('manager absent, read failure and empty inventory remain distinct and profile-scoped', () => {
  const empty = setup([]);
  assert.deepEqual(empty.snapshot(), { rows: [], issue: '' });
  empty.panel.close();
  for (const opts of [{ absent: true }, { throws: true }]) {
    const { snapshot } = setup([], opts);
    assert.match(snapshot().issue, opts.absent ? /not loaded/ : /read failed/);
    assert.match(snapshot().issue, /fixture\/test/);
    assert.doesNotMatch(snapshot().issue, /PRIVATE/);
  }
});

test('manual probes have independent lifetimes and no registration or restart side effects', async () => {
  const f = setup([row('first'), row('second', { state: 'disabled' })]);
  assert.equal(f.probes.length, 0);
  f.apply('probe', 'first');
  f.apply('probe', 'first');
  f.apply('probe', 'second');
  assert.deepEqual(
    f.probes.map((p) => p.name),
    ['first', 'second'],
  );
  const leak = ['Authorization:', 'Bearer', 'PRIVATE'].join(' ') + '\nTOKEN=PRIVATE https://' + ['u', 'PRIVATE'].join(':') + '@example/?key=PRIVATE';
  f.probes[1]!.resolve({
    ...ok,
    toolNames: ['ping', 'https://private/api?key=PRIVATE', ['sk', 'fixture'.repeat(4)].join('-')],
    truncated: true,
  });
  f.probes[0]!.resolve({
    ok: false,
    stage: 'list',
    durationMs: 10,
    message: 'HTTP 403 ' + leak,
    closeConfirmed: false,
    cleanupError: leak,
  });
  await tick();
  const [a, b] = f.snapshot().rows;
  assert.match(a!.summary, /tools\/list.*rejected.*10 ms.*Close unconfirmed/);
  assert.match(b!.detail, /ping/);
  assert.match(b!.detail, /truncated/);
  assert.doesNotMatch(b!.detail, /PRIVATE/);
  assert.match(b!.label, /Disabled/);
  assert.doesNotMatch(JSON.stringify(f.events), /PRIVATE|example|Authorization:|TOKEN=/);
  f.apply('restart', 'second');
  assert.deepEqual(f.restarts, []);
  f.panel.close();
});

test('replacement, removal and close fence late completions and stale confirmations', async () => {
  const f = setup([row('a'), row('b')]);
  f.apply('probe', 'a');
  f.apply('probe', 'b');
  const revision = f.snapshot().rows[0]!.revision;
  f.configs.a = { transport: 'stdio', command: 'new' };
  await f.update([row('a')]);
  for (const p of f.probes) {
    assert.ok(p.signal.aborted);
    p.resolve({ ...ok, toolNames: ['STALE'] });
  }
  f.panel.action({ type: 'mcp', scope: 'restart', text: 'a', revision });
  await tick();
  assert.deepEqual(f.restarts, []);
  assert.equal(f.snapshot().rows[0]!.summary, '');
  f.apply('probe', 'a');
  const length = f.events.length;
  f.panel.close();
  assert.ok(f.signal()?.aborted);
  f.probes.at(-1)!.resolve(ok);
  await tick();
  assert.equal(f.events.length, length);
});

test('host cleanup blocks operations; expired and rejected grants and missing credentials carry a profile remedy', async () => {
  const f = setup([
    row('cleanup', {
      state: 'failed',
      reason: 'cleanup',
      result: { closeConfirmed: true, cleanupError: 'private' },
    }),
    row('unclosed', { state: 'failed', reason: 'unclosed-generation' }),
    row('credentials', {
      state: 'waiting-credentials',
      lastError: 'credential "FIXTURE_REF" is not configured',
    }),
    row('expired', { state: 'waiting-authorization', reason: 'expired', lastError: 'expired' }),
    row('denied', { state: 'waiting-authorization', reason: 'rejected', lastError: 'rejected' }),
    row('empty', { state: 'connected', toolCount: 0, connectedAt: 2 }),
  ]);
  for (const r of f.snapshot().rows.slice(0, 2)) {
    assert.match(r.next, /Restart the DSH host/);
    assert.equal(r.probe, false);
    assert.equal(r.restart, false);
  }
  for (const r of f.snapshot().rows.slice(2, 5)) assert.match(r.next, /fixture\/test/);
  assert.match(f.snapshot().rows[2]!.next, /FIXTURE_REF/);
  assert.match(f.snapshot().rows[2]!.next, /\$DSH_HOME\/\.credentials\.yaml/);
  f.apply('probe', 'empty');
  f.probes[0]!.resolve(ok);
  await tick();
  assert.match(f.snapshot().rows[5]!.summary, /passed · 0 tools/);
  f.apply('probe', 'empty');
  f.probes[1]!.resolve({
    ok: false,
    stage: 'connect',
    durationMs: 10000,
    message: 'timed out',
    closeConfirmed: true,
  });
  await tick();
  assert.match(f.snapshot().rows[5]!.summary, /Connect · Timed out · 10000 ms/);
  f.panel.close();
});

test('a sanitized server label still addresses only the original revision', async () => {
  const original = 'service\u202e\x9d';
  const f = setup([row(original), row('service��')]);
  const [first, second] = f.snapshot().rows;
  assert.ok(first && second);
  assert.doesNotMatch(JSON.stringify(f.events), /[\u202e\x9d]/);
  f.panel.action({ type: 'mcp', scope: 'probe', text: first.name, revision: first.revision });
  assert.deepEqual(f.probes.map(p => p.name), [original]);
  f.probes[0]!.resolve(ok);
  await tick();
  f.panel.close();
});
