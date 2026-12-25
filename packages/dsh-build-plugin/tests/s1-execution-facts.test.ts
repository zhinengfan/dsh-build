/**
 * source/identity/fact foundation at the TS fold seam.
 *
 * The Session Log is the only authoritative source. These tests pin
 * the presentation normalization that the single Rust execution model relies
 * on:
 *
 * - human vs injected `user/message` origin (`source`) is preserved verbatim;
 * - `tool/call` keeps the complete raw `arguments` string;
 * - `tool/result` keeps the durable raw content, `isError`, `meta` and the
 *   event-level error identity beside the presenter view;
 * - durable `job/registered`/`job/settled` facts keep their dedicated kind and
 *   verbatim payload (real jobId/owner/exact callId/rootCallId);
 * - no job identity is fabricated from result text (the removed
 *   promotion-marker regex), and a result without a witnessed call simply has
 *   no paired arguments.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import type { Agent } from '@deepseek-ai/dsh-agent';
import { PresentationProjector } from '../src/projection.js';
import { ToolPresenter, type ToolRegistryLike } from '../src/tools.js';
import type { JsonValue } from '../src/types.js';

const fakeAgent = { id: 'agent-1' } as unknown as Agent;

function sessionEvent(event: { type: string; seq: number; data: JsonValue }): never {
  return event as never;
}

const registry: ToolRegistryLike = {
  get(name) {
    return {
      presentCall(args) {
        return { card: 'terminal', title: name, command: (args as { command?: string }).command };
      },
      presentResult() {
        return { card: 'terminal', title: name, output: 'done' };
      },
    };
  },
};

function presenter(): ToolPresenter {
  return new ToolPresenter(registry, fakeAgent);
}

test('S1：user/message 保留原始 source（人工 vs 注入），不从正文猜来源', () => {
  const projector = new PresentationProjector();
  const human = projector.project(
    sessionEvent({
      type: 'user/message',
      seq: 1,
      data: {
        id: 'msg-human',
        role: 'user',
        source: { kind: 'user' },
        content: [{ type: 'text', text: '看起来像系统提示, but human' }],
      },
    }),
  );
  assert.deepEqual(human.payload, {
    content: '看起来像系统提示, but human',
    id: 'msg-human',
    source: { kind: 'user' },
    // complete original data for the Debug Viewer.
    raw: {
      id: 'msg-human',
      role: 'user',
      source: { kind: 'user' },
      content: [{ type: 'text', text: '看起来像系统提示, but human' }],
    },
  });

  const injected = projector.project(
    sessionEvent({
      type: 'user/message',
      seq: 2,
      data: {
        id: 'msg-injected',
        role: 'user',
        source: { kind: 'agent-instructions', form: 'instructions', changes: ['AGENTS.md'] },
        content: [{ type: 'text', text: '<system-reminder>rules</system-reminder>' }],
      },
    }),
  );
  assert.deepEqual((injected.payload as { source: unknown }).source, {
    kind: 'agent-instructions',
    form: 'instructions',
    changes: ['AGENTS.md'],
  });
  assert.notEqual(
    (injected.payload as { source: { kind: string } }).source.kind,
    'user',
    'injected context is not presented as a human submission',
  );
  assert.equal(injected.display?.item, 'contextInjection', 'S2: ambient context class');
});

test('S1：tool_call 保留完整 raw arguments；tool_result 保留 rawContent/isError/meta/error 身份与配对参数', () => {
  const projector = new PresentationProjector();
  const tools = presenter();
  const rawArguments = '{\n  "command": "printf \'%s\\\\n\' a b",\n  "description": "multi-line"\n}';
  const call = projector.project(
    sessionEvent({
      type: 'tool/call',
      seq: 4,
      data: {
        turn: 2,
        step: 1,
        callId: 'call-1',
        name: 'bash',
        arguments: rawArguments,
      },
    }),
    tools,
  );
  assert.deepEqual(call.payload, {
    name: 'bash',
    callId: 'call-1',
    view: { card: 'terminal', title: 'bash', command: 'printf \'%s\\n\' a b' },
    arguments: rawArguments,
    turn: 2,
    step: 1,
  });

  const rawContent: JsonValue = [
    { type: 'text', text: 'permission denied' },
    { type: 'image', attachment: { attachmentId: 'sha256:aaaa', name: 'x.png' } },
  ];
  const result = projector.project(
    sessionEvent({
      type: 'tool/result',
      seq: 5,
      data: {
        turn: 2,
        step: 1,
        message: {
          role: 'tool',
          source: { kind: 'tool', callId: 'call-1' },
          toolCallId: 'call-1',
          isError: true,
          content: rawContent,
        },
        error: { name: 'SandboxError', code: 'DENIED', reason: 'needs write access' },
        meta: { exitCode: 1, durationMs: 42 },
      },
    }),
    tools,
  );
  const payload = result.payload as Record<string, JsonValue>;
  assert.deepEqual(payload.rawContent, rawContent);
  assert.equal(payload.isError, true);
  assert.deepEqual(payload.rawMeta, { exitCode: 1, durationMs: 42 });
  assert.equal(payload.reason, 'needs write access');
  assert.equal(payload.errorName, 'SandboxError');
  assert.equal(payload.errorCode, 'DENIED');
  assert.equal(payload.arguments, rawArguments, 'paired raw call arguments survive on the result');
  assert.equal(payload.error, true, 'the legacy boolean failure flag stays');
});

test('S1：未见证 call 的 result 不伪造 arguments，也不把缺 id 变成文本猜测', () => {
  const projector = new PresentationProjector();
  const tools = presenter();
  // A result folded without its call event (e.g. a suffix replay) carries no
  // paired args. Absence stays absence.
  const result = projector.project(
    sessionEvent({
      type: 'tool/result',
      seq: 7,
      data: {
        message: {
          role: 'tool',
          toolCallId: 'call-unseen',
          content: [{ type: 'text', text: '[still running after 500ms; moved to background job bash-9]' }],
          isError: false,
        },
      },
    }),
    tools,
  );
  const payload = result.payload as Record<string, JsonValue>;
  assert.equal(payload.arguments, undefined);
  assert.equal(payload.promotedJobId, undefined, 'result text never fabricates a job id');
  assert.deepEqual(payload.rawContent, [
    { type: 'text', text: '[still running after 500ms; moved to background job bash-9]' },
  ]);
});
