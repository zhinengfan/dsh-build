/**
 * acceptance tests (presentation-model note): the tool presenter
 * bridge consumes `ctx.tools.get(agent)` + `ToolDefinition.presentCall/
 * presentResult` and ALWAYS yields a stable JSON view — generic fallback when
 * the presenter is missing, throws, or the view is not JSON-serializable.
 * No hardcoded per-tool-name cards; Grok is never constructed as a domain.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { ToolPresenter } from '../src/tools.js';
import type { ToolRegistryLike } from '../src/tools.js';
import type { Agent } from '@deepseek-ai/dsh-agent';

const fakeAgent = { id: 'agent-1' } as unknown as Agent;

test('presentCall 走 registry presenter；缺失时 generic 兜底', () => {
  const registry: ToolRegistryLike = {
    get(name, _scope) {
      assert.equal(name, 'fs_read');
      return {
        presentCall(args) {
          return { card: 'generic', title: 'Read src/a.ts', kind: 'read', rawInput: args };
        },
      };
    },
  };
  const presenter = new ToolPresenter(registry, fakeAgent);
  const view = presenter.presentCall('fs_read', 'c1', '{"path":"src/a.ts"}');
  assert.deepEqual(view, {
    card: 'generic',
    title: 'Read src/a.ts',
    kind: 'read',
    rawInput: { path: 'src/a.ts' },
  });

  // Unknown tool (no definition): generic fallback with the raw input.
  const unknown = presenter.presentCall('mystery.tool', 'c2', '{"x":1}');
  assert.deepEqual(unknown, { card: 'generic', title: 'mystery.tool', kind: 'other', rawInput: { x: 1 } });
});

test('presentResult 收到 call 的同一份 args（callId 配对）；generic 兜底', () => {
  let receivedArgs: unknown = null;
  const registry: ToolRegistryLike = {
    get(name) {
      return {
        presentResult(args, result) {
          receivedArgs = args;
          return { card: 'terminal', title: `Ran ${name}`, output: 'ok', exitCode: 0 };
        },
      };
    },
  };
  const presenter = new ToolPresenter(fakeAgent === undefined ? undefined : registry, fakeAgent);
  presenter.presentCall('bash', 'c9', '{"command":"ls"}');
  const view = presenter.presentResult('bash', 'c9', {
    content: [{ type: 'text', text: 'raw' }],
    isError: false,
  });
  assert.deepEqual(receivedArgs, { command: 'ls' }, 'args paired by callId');
  assert.deepEqual(view, { card: 'terminal', title: 'Ran bash', output: 'ok', exitCode: 0 });

  // No presenter at all (registry without the tool): generic result fallback
  // keeps both the paired raw input and raw result text — never an interrupted
  // transcript.
  const empty = new ToolPresenter({ get: () => undefined }, fakeAgent);
  empty.presentCall('mystery.tool', 'unknown-1', '{"x":1}');
  const fallback = empty.presentResult('mystery.tool', 'unknown-1', {
    content: [{ type: 'text', text: 'raw result text' }],
    isError: true,
  });
  assert.deepEqual(fallback, {
    card: 'generic',
    title: 'mystery.tool',
    rawInput: { x: 1 },
    content: [{ type: 'text', text: 'raw result text' }],
  });
});

test('presenter 抛错或返回不可序列化值时兜底 generic，不中断', () => {
  const throwing: ToolRegistryLike = {
    get() {
      return {
        presentCall() {
          throw new Error('boom');
        },
      };
    },
  };
  const presenter = new ToolPresenter(throwing, fakeAgent);
  const view = presenter.presentCall('bad.tool', 'c1', '{"a":1}') as Record<string, unknown>;
  assert.equal(view.card, 'generic');
  assert.equal(view.title, 'bad.tool');
  assert.deepEqual(view.rawInput, { a: 1 });

  // Non-JSON-safe view (BigInt is not serializable) → generic fallback.
  const cyclic: ToolRegistryLike = {
    get() {
      return {
        presentCall() {
          const obj: Record<string, unknown> = { card: 'generic', title: 'x' };
          obj.self = obj;
          return obj;
        },
      };
    },
  };
  const cyclicPresenter = new ToolPresenter(cyclic, fakeAgent);
  const fallback = cyclicPresenter.presentCall('cyclic.tool', 'c2', undefined) as Record<string, unknown>;
  assert.equal(fallback.card, 'generic');
  assert.equal(fallback.title, 'cyclic.tool');
});

test('presenter 缺 registry 或 agent 时直接 generic（测试/降级路径）', () => {
  const noRegistry = new ToolPresenter(undefined, fakeAgent);
  assert.equal((noRegistry.presentCall('t', 'c1', '{"k":1}') as Record<string, unknown>).card, 'generic');
  const noAgent = new ToolPresenter({ get: () => undefined }, undefined);
  assert.equal((noAgent.presentResult('t', 'c1', { content: [], isError: false }) as Record<string, unknown>).card, 'generic');
});
