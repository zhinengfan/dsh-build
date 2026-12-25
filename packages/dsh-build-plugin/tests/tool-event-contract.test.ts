import { test } from 'node:test';
import assert from 'node:assert/strict';

import type { Agent } from '@deepseek-ai/dsh-agent';
import { PresentationProjector } from '../src/projection.js';
import { ToolPresenter, type ToolRegistryLike } from '../src/tools.js';
import { setUiLocale } from '../src/i18n.js';
import type { JsonValue } from '../src/types.js';

const fakeAgent = { id: 'agent-1' } as unknown as Agent;

function sessionEvent(event: {
  type: string;
  seq: number;
  data: JsonValue;
}): never {
  return event as never;
}

test('真实 tool/result event（0.1.7-rc.2 扁平 ToolResultMessage）按 callId 恢复 name，并传入 message.content', () => {
  const seen: { name?: string; args?: unknown; result?: unknown } = {};
  const registry: ToolRegistryLike = {
    get(name) {
      seen.name = name;
      return {
        presentCall(args) {
          return { card: 'terminal', title: name, command: (args as { command: string }).command };
        },
        presentResult(args, result) {
          seen.args = args;
          seen.result = result;
          return {
            card: 'terminal',
            title: name,
            output: 'permission denied',
            failed: result.isError,
          };
        },
      };
    },
  };
  const presenter = new ToolPresenter(registry, fakeAgent);
  const projector = new PresentationProjector();

  const call = projector.project(
    sessionEvent({
      type: 'tool/call',
      seq: 1,
      data: {
        turn: 1,
        step: 1,
        callId: 'call-1',
        name: 'bash',
        arguments: '{"command":"cat secret.txt"}',
      },
    }),
    presenter,
  );
  assert.deepEqual((call.payload as { name: string }).name, 'bash');

  const result = projector.project(
    sessionEvent({
      type: 'tool/result',
      seq: 2,
      data: {
        turn: 1,
        step: 1,
        // 0.1.7-rc.2 producer shape: role-'tool' ToolResultMessage with
        // toolCallId + isError TOP-LEVEL and content already the flat result
        // blocks (dsh-llm message.d.ts:153; the nested `{type:'tool-result'}`
        // block no longer exists in ContentBlockMap). `meta` stays an
        // EVENT-level member; the event-level `error` is optional even when
        // isError is true (dsh-session types.d.ts:374).
        message: {
          id: 'm1',
          role: 'tool',
          source: { kind: 'tool', callId: 'call-1' },
          toolCallId: 'call-1',
          isError: true,
          content: [{ type: 'text', text: 'permission denied' }],
        },
        meta: { exitCode: 13 },
      },
    }),
    presenter,
  );

  assert.equal(seen.name, 'bash', 'presenter lookup uses the call name');
  assert.deepEqual(seen.args, { command: 'cat secret.txt' }, 'raw call args are paired by callId');
  assert.deepEqual(seen.result, {
    content: [{ type: 'text', text: 'permission denied' }],
    isError: true,
    meta: { exitCode: 13 },
  });
  assert.deepEqual(result.payload, {
    name: 'bash',
    callId: 'call-1',
    error: true,
    // the durable result facts beside the presenter view.
    isError: true,
    rawContent: [{ type: 'text', text: 'permission denied' }],
    rawMeta: { exitCode: 13 },
    arguments: '{"command":"cat secret.txt"}',
    turn: 1,
    step: 1,
    view: {
      card: 'terminal',
      title: 'bash',
      output: 'permission denied',
      failed: true,
    },
  });

  const replacement = projector.project(
    sessionEvent({
      type: 'tool/result',
      seq: 3,
      data: {
        message: {
          id: 'm2',
          role: 'tool',
          source: { kind: 'tool', callId: 'call-1' },
          toolCallId: 'call-1',
          isError: false,
          content: [{ type: 'text', text: 'replacement output' }],
        },
      },
    }),
    presenter,
  );
  assert.equal((replacement.payload as { name: string }).name, 'bash');
  assert.equal((replacement.payload as { view: { title: string } }).view.title, 'bash');
});

test('0.1.7-rc.2：仅 message.isError=true（无事件级 error）也按失败呈现，不渲染为成功', () => {
  // The host documents the event-level `error` as OPTIONAL even when the
  // message has isError: true (dsh-session types.d.ts:374, 0.1.7-rc.2), and
  // the synthetic crash-recovery closers (dsh-session repair.ts) set ONLY
  // message.isError. A projection that derives failure from the event-level
  // error alone renders those tool results as successes.
  const seen: { result?: unknown } = {};
  const registry: ToolRegistryLike = {
    get(name) {
      return {
        presentResult(_args, result) {
          seen.result = result;
          return { card: 'terminal', title: name, output: 'boom', failed: result.isError };
        },
      };
    },
  };
  const presenter = new ToolPresenter(registry, fakeAgent);
  const projector = new PresentationProjector();
  // Pair the result to its call through the product path (tool/call first).
  projector.project(
    sessionEvent({
      type: 'tool/call',
      seq: 1,
      data: { turn: 2, step: 1, callId: 'call-9', name: 'bash', arguments: '{"command":"false"}' },
    }),
    presenter,
  );
  const result = projector.project(
    sessionEvent({
      type: 'tool/result',
      seq: 2,
      data: {
        turn: 2,
        step: 1,
        message: {
          id: 'm3',
          role: 'tool',
          source: { kind: 'tool', callId: 'call-9' },
          toolCallId: 'call-9',
          isError: true,
          content: [{ type: 'text', text: 'boom' }],
        },
        // NO event-level `error` — the shape under test.
      },
    }),
    presenter,
  );
  const handed = seen.result as { content?: unknown; isError?: boolean; meta?: unknown };
  assert.equal(handed.isError, true, 'presentResult must receive isError from message.isError');
  assert.deepEqual(handed.content, [{ type: 'text', text: 'boom' }], 'content is the flat message.content');
  assert.equal(handed.meta, undefined);
  assert.equal((result.payload as { name?: string }).name, 'bash');
  assert.equal(
    (result.payload as { error?: boolean }).error,
    true,
    'an isError-only tool failure must project as a failure, never as a success',
  );
});

test('host-facts C1：deny 路径的 error.reason 经投影透传到 payload（真实 0.2.0 deny 形状）', () => {
  // fact1-deny-reason.json（真实 deny 路径落盘形状）：durable tool/result 的
  // error 三字段俱全 { name, code, reason }。reason 是 raw user-facing reason
  // —— 投影必须把它带到 presentation payload（渲染失败卡 reason 行的数据源），
  // 且只进呈现面、绝不进 message.content（宿主语义，模型不可见）。
  const registry: ToolRegistryLike = {
    get(name) {
      return {
        presentResult(_args, result) {
          return { card: 'generic', title: name, failed: result.isError };
        },
      };
    },
  };
  const presenter = new ToolPresenter(registry, fakeAgent);
  const projector = new PresentationProjector();
  projector.project(
    sessionEvent({
      type: 'tool/call',
      seq: 1,
      data: { turn: 1, step: 1, callId: 'd1', name: 'bash', arguments: '{}' },
    }),
    presenter,
  );
  const result = projector.project(
    sessionEvent({
      type: 'tool/result',
      seq: 2,
      data: {
        turn: 1,
        step: 1,
        message: {
          id: 'm-deny',
          role: 'tool',
          source: { kind: 'tool', callId: 'd1' },
          toolCallId: 'd1',
          isError: true,
          content: [{ type: 'text', text: 'Error: blocked by probe policy' }],
        },
        error: {
          name: 'AutoReviewDeniedError',
          code: 'AUTO_REVIEW_DENIED',
          reason: 'exact scope was not authorized (probe raw user-facing reason)',
        },
      },
    }),
    presenter,
  );
  assert.equal(
    (result.payload as { reason?: string }).reason,
    'exact scope was not authorized (probe raw user-facing reason)',
    'the raw user-facing reason must ride the projected payload verbatim',
  );
});

test('host-facts C1：无 reason 的失败（0.2.0 合成路径恒缺席）投影不带 reason 字段（不造空串）', () => {
  // fact1-scheduler-prepare-failure.json：合成失败路径的 error 只有
  // { name, code }——reason 恒缺席。投影必须保持缺席（字段不存在），
  // 绝不造空串。
  const registry: ToolRegistryLike = {
    get(name) {
      return {
        presentResult(_args, result) {
          return { card: 'generic', title: name, failed: result.isError };
        },
      };
    },
  };
  const presenter = new ToolPresenter(registry, fakeAgent);
  const projector = new PresentationProjector();
  projector.project(
    sessionEvent({
      type: 'tool/call',
      seq: 1,
      data: { turn: 1, step: 1, callId: 'c2', name: 'bash', arguments: '{}' },
    }),
    presenter,
  );
  const result = projector.project(
    sessionEvent({
      type: 'tool/result',
      seq: 2,
      data: {
        turn: 1,
        step: 1,
        message: {
          id: 'interrupted-tool-result-c2-20',
          role: 'tool',
          toolCallId: 'c2',
          isError: true,
          content: [{ type: 'text', text: 'The tool call was interrupted after it was recorded, but no result was durably recorded.' }],
        },
        error: { name: 'ToolOutcomeUnknownError', code: 'TOOL_OUTCOME_UNKNOWN' },
      },
    }),
    presenter,
  );
  const payload = result.payload as { reason?: unknown };
  assert.equal(payload.reason, undefined);
  assert.ok(
    !('reason' in payload),
    'a reason-less failure must not carry a reason key at all',
  );
});

test('host-facts C1 修复：真实 offload 事件序列派生已卸载占位（与 deriveMessages oracle 同形）', () => {
  // 原始 user/message（seq 8，图片块不带 offloaded 标志）→ image/offload
  // （seq 16，targets 指回 seq 8）。 MAJOR-1 的事实：`offloaded:true`
  // 只存在于宿主 deriveMessages() 的派生消息里，原始事件永不该有——所以
  // 占位态由投影器从 offload 记录 + 原始内容派生（只读，不改日志）。
  setUiLocale('zh');
  const userMessageEvent = sessionEvent({
    type: 'user/message',
    seq: 8,
    data: {
      content: [
        { type: 'text', text: 'look at these' },
        {
          type: 'image',
          attachment: {
            attachmentId: 'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
            name: 'first.png',
            mediaType: 'image/png',
            bytes: 1,
            width: 1,
            height: 1,
          },
        },
        {
          type: 'image',
          attachment: {
            attachmentId: 'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
            name: 'second.png',
            mediaType: 'image/png',
            bytes: 1,
            width: 1,
            height: 1,
          },
        },
      ],
      source: { kind: 'user' },
      role: 'user',
      id: 'message-offload',
    },
  });
  const imageOffloadEvent = sessionEvent({
    type: 'image/offload',
    seq: 16,
    data: { targets: [{ seq: 8, imageIndexes: [0] }] },
  });
  // Oracle：dump 里 derivedUserMessage 的派生形状（块 0 带 offloaded:true，
  // 块 1 不变）经同一条投影函数的输出。派生占位必须与它一致。
  const oracle = new PresentationProjector().project(
    sessionEvent({
      type: 'user/message',
      seq: 8,
      data: {
        content: [
          { type: 'text', text: 'look at these' },
          {
            type: 'image',
            attachment: {
              attachmentId: 'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
              name: 'first.png',
            },
            offloaded: true,
          },
          {
            type: 'image',
            attachment: {
              attachmentId: 'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa',
              name: 'second.png',
            },
          },
        ],
      },
    }),
  );

  // 冷回放（fold 预播种）：seq 8 的投影天生带卸载占位；无迟到更新。
  const replay = new PresentationProjector();
  const folded = replay.fold([userMessageEvent, imageOffloadEvent]);
  const replayUser = folded.find((event) => event.kind === 'user_message');
  assert.equal(
    (replayUser?.payload as { content?: string }).content,
    (oracle.payload as { content: string }).content,
    'the replay-fold user projection must equal the derived-shape oracle',
  );
  assert.equal(
    (replayUser?.payload as { content?: string }).content,
    'look at these[Image 1 · 已卸载 · first.png][Image 2]',
    'the offloaded block shows the marker with its attachment name; the untouched block stays plain',
  );
  assert.deepEqual(replay.drainDeferredUserUpdates(), [], 'a pre-seeded fold needs no late update');

  // live（单事件投影）：offload 事件之后补一个只读 user_message_update。
  const live = new PresentationProjector();
  const before = live.project(userMessageEvent);
  assert.equal(
    (before.payload as { content: string }).content,
    'look at these[Image 1][Image 2]',
    'before the offload record the images render plain (反例：无 offload 事件不受影响)',
  );
  const offloaded = live.project(imageOffloadEvent);
  // 转发事件保持 verbatim targets + 派生 resolved 名字注记。
  assert.deepEqual((offloaded.payload as { targets: unknown }).targets, [
    { seq: 8, imageIndexes: [0] },
  ]);
  assert.deepEqual((offloaded.payload as { resolved?: unknown }).resolved, [
    { seq: 8, names: ['first.png'] },
  ]);
  const updates = live.drainDeferredUserUpdates();
  assert.equal(updates.length, 1, 'exactly one deferred update for the one affected message');
  const update = updates[0];
  assert.ok(update !== undefined, 'the deferred update exists');
  assert.equal(update.kind, 'user_message_update');
  assert.equal(update.control, true);
  assert.equal(update.seq, 0xffffffff, 'control events never carry a durable seq');
  assert.deepEqual(update.payload, {
    seq: 8,
    content: 'look at these[Image 1 · 已卸载 · first.png][Image 2]',
  });
  assert.deepEqual(
    (update.payload as { content: string }).content,
    (oracle.payload as { content: string }).content,
    'the live-settled text equals the replay/oracle text (live 与冷回放同形)',
  );
  assert.deepEqual(live.drainDeferredUserUpdates(), [], 'the queue drains once');

  // en locale 同语义（双语）。
  setUiLocale('en');
  const en = new PresentationProjector();
  const enFolded = en.fold([userMessageEvent, imageOffloadEvent]);
  assert.equal(
    (enFolded.find((event) => event.kind === 'user_message')?.payload as { content: string })
      .content,
    'look at these[Image 1 · offloaded · first.png][Image 2]',
  );
  setUiLocale('zh');
});

test('host-facts C1 修复：offload 目标只作用于被指消息（其他图片消息不受影响）', () => {
  setUiLocale('zh');
  const projector = new PresentationProjector();
  const target = sessionEvent({
    type: 'user/message',
    seq: 8,
    data: {
      content: [{ type: 'image', attachment: { attachmentId: 'sha256:aaaa', name: 'first.png' } }],
    },
  });
  const bystander = sessionEvent({
    type: 'user/message',
    seq: 9,
    data: {
      content: [{ type: 'image', attachment: { attachmentId: 'sha256:bbbb', name: 'other.png' } }],
    },
  });
  const offload = sessionEvent({
    type: 'image/offload',
    seq: 16,
    data: { targets: [{ seq: 8, imageIndexes: [0] }] },
  });
  const folded = projector.fold([target, bystander, offload]);
  assert.equal(
    (folded.find((event) => event.seq === 8)?.payload as { content: string }).content,
    '[Image 1 · 已卸载 · first.png]',
  );
  assert.equal(
    (folded.find((event) => event.seq === 9)?.payload as { content: string }).content,
    '[Image 1]',
    'a message the offload record does not point at stays unmarked',
  );
});

test('S1：promoted 文本标记不再伪造 job 身份；tool_result 原样保留 rawContent/isError/arguments/error 事实', () => {
  // The promoteOnTimeout marker line is ordinary durable result text.
  // removes the old whole-line regex that promoted that text into a job id:
  // job identity now comes only from the host's durable job/registered
  // fact's exact toolCall.callId. The same result still forwards every
  // durable fact it actually carries (raw content, isError, meta, error
  // name/code and the paired raw arguments) for detail/round-trip.
  const durableText =
    'HOST_FACTS_PROMOTE\n[still running after 500ms; moved to background job bash-1]\nThe command keeps running in the background.';
  const rawArguments = '{"command":"echo HOST_FACTS_PROMOTE; sleep 30","description":"marker echo"}';
  const presenter = new ToolPresenter(
    {
      get() {
        return {
          presentResult() {
            return { card: 'terminal', title: 'echo HOST_FACTS_PROMOTE; sleep 30', output: durableText };
          },
        };
      },
    },
    fakeAgent,
  );
  const projector = new PresentationProjector();
  const call = projector.project(
    sessionEvent({
      type: 'tool/call',
      seq: 15,
      data: { turn: 1, step: 1, callId: 'b1', name: 'bash', arguments: rawArguments },
    }),
    presenter,
  );
  const result = projector.project(
    sessionEvent({
      type: 'tool/result',
      seq: 18,
      data: {
        turn: 1,
        step: 1,
        message: {
          role: 'tool',
          source: { kind: 'tool', callId: 'b1' },
          toolCallId: 'b1',
          isError: false,
          content: [{ type: 'text', text: durableText }],
        },
        meta: { exitCode: 0, durationMs: 12 },
      },
    }),
    presenter,
  );
  const callPayload = call.payload as { arguments?: string };
  const payload = result.payload as {
    promotedJobId?: string;
    arguments?: string;
    isError?: boolean;
    rawContent?: Array<{ type: string; text: string }>;
    rawMeta?: unknown;
  };
  assert.equal(callPayload.arguments, rawArguments, 'the complete raw call arguments survive');
  assert.equal(payload.arguments, rawArguments, 'the result carries the paired raw arguments');
  assert.equal(
    payload.promotedJobId,
    undefined,
    'a promotion marker in result text must not fabricate a job id',
  );
  assert.deepEqual(payload.rawContent, [{ type: 'text', text: durableText }]);
  assert.equal(payload.isError, false);
  assert.deepEqual(payload.rawMeta, { exitCode: 0, durationMs: 12 });
});

test('S1：job/registered 与 job/settled 以专用 kind 原样转发（真实 jobId/owner/toolCall 身份）', () => {
  const projector = new PresentationProjector();
  const registration = {
    jobId: 'bash-7f3a',
    owner: 'session-parent',
    kind: 'bash',
    label: 'sleep 1 && echo done',
    startedAt: 1000,
    toolCall: { callId: 'call-child-1', rootCallId: 'call-root' },
  };
  const registered = projector.project(
    sessionEvent({ type: 'job/registered', seq: 3, data: registration }),
  );
  assert.equal(registered.kind, 'job_registered');
  assert.deepEqual(registered.payload, registration);
  const settled = projector.project(
    sessionEvent({
      type: 'job/settled',
      seq: 9,
      data: {
        ...registration,
        finishedAt: 2012,
        status: 'completed',
        cause: 'producer',
        producerReported: true,
        detail: 'exit code: 3',
      },
    }),
  );
  assert.equal(settled.kind, 'job_settled');
  assert.deepEqual((settled.payload as { toolCall: unknown }).toolCall, {
    callId: 'call-child-1',
    rootCallId: 'call-root',
  });
  assert.equal((settled.payload as { detail: string }).detail, 'exit code: 3');
});

test('host-facts C1 修复（验收 5a 闭合链 TS 半）：dump 合成事件原样喂投影器 → payload 断言', () => {
  // 的 toolResults（真实 c1 结果 + 两条宿主合成闭合结果）。合成路径的
  // error 只有 { name, code }——reason 恒缺席；投影必须带 error:true 且
  // 不造 reason 键。Rust 半（payload → 渲染）由 tests/host_facts_c1.rs
  // 的 failed_card_renders_reason_row_when_present_and_none_when_absent 承载。
  const presenter = new ToolPresenter(
    {
      get() {
        return {
          presentResult(_args, result) {
            return { card: 'generic', title: 'p', failed: result.isError };
          },
        };
      },
    },
    fakeAgent,
  );
  const projector = new PresentationProjector();
  for (const callId of ['c1', 'c2', 'c3']) {
    projector.project(
      sessionEvent({
        type: 'tool/call',
        seq: callId === 'c1' ? 15 : callId === 'c2' ? 17 : 19,
        data: { turn: 1, step: 1, callId, name: 'p', arguments: '{"id":"1"}' },
      }),
      presenter,
    );
  }
  const realResult = projector.project(
    sessionEvent({
      type: 'tool/result',
      seq: 18,
      data: {
        turn: 1,
        step: 1,
        message: {
          role: 'tool',
          source: { kind: 'tool', callId: 'c1' },
          toolCallId: 'c1',
          content: [{ type: 'text', text: 'done-1' }],
          isError: false,
        },
      },
    }),
    presenter,
  );
  assert.equal((realResult.payload as { error?: boolean }).error, undefined);
  assert.ok(!('reason' in (realResult.payload as object)));
  const unknownOutcome = projector.project(
    sessionEvent({
      type: 'tool/result',
      seq: 20,
      data: {
        turn: 1,
        step: 1,
        message: {
          id: 'interrupted-tool-result-c2-20',
          role: 'tool',
          toolCallId: 'c2',
          isError: true,
          source: { kind: 'tool', callId: 'c2' },
          content: [
            {
              type: 'text',
              text: 'The tool call was interrupted after it was recorded, but no result was durably recorded. Its outcome is unknown. Decide whether to retry from the tool semantics: retry only if the operation is read-only or idempotent; if it may have side effects, first verify external state or ask the user. Do not retry blindly.',
            },
          ],
        },
        error: { name: 'ToolOutcomeUnknownError', code: 'TOOL_OUTCOME_UNKNOWN' },
      },
    }),
    presenter,
  );
  assert.equal((unknownOutcome.payload as { error?: boolean }).error, true);
  assert.equal((unknownOutcome.payload as { callId?: string }).callId, 'c2');
  assert.ok(
    !('reason' in (unknownOutcome.payload as object)),
    'the synthetic closure never fabricates a reason key',
  );
  const notStarted = projector.project(
    sessionEvent({
      type: 'tool/result',
      seq: 21,
      data: {
        turn: 1,
        step: 1,
        message: {
          id: 'interrupted-tool-result-c3-21',
          role: 'tool',
          toolCallId: 'c3',
          isError: true,
          source: { kind: 'tool', callId: 'c3' },
          content: [
            {
              type: 'text',
              text: 'The tool call was interrupted before the Harness recorded it as started. Retry it if it is still needed.',
            },
          ],
        },
        error: { name: 'ToolNotStartedError', code: 'TOOL_NOT_STARTED' },
      },
    }),
    presenter,
  );
  assert.equal((notStarted.payload as { error?: boolean }).error, true);
  assert.ok(!('reason' in (notStarted.payload as object)));
});

test('tool/result 保留三态 isError：缺省无错误时省略 isError，显式布尔与事件 error 按实传递（含无 presenter 回退）', () => {
  const seenIsError: boolean[] = [];
  const registry: ToolRegistryLike = {
    get(name) {
      return {
        presentCall() {
          return { card: 'read', title: name, path: 'a.ts' };
        },
        presentResult(_args, result) {
          assert.equal(
            'rawIsError' in (result as unknown as Record<string, unknown>),
            false,
            'presentResult must not receive internal rawIsError field',
          );
          seenIsError.push(result.isError);
          return { card: 'read', title: name, path: 'a.ts' };
        },
      };
    },
  };
  const presenter = new ToolPresenter(registry, fakeAgent);

  for (const usePresenter of [true, false]) {
    const projector = new PresentationProjector();
    const activePresenter = usePresenter ? presenter : undefined;

    // 1. Omitted message.isError + no error -> payload must omit isError (not fabricate false).
    projector.project(
      sessionEvent({
        type: 'tool/call',
        seq: 1,
        data: { turn: 1, step: 1, callId: 'u1', name: 'read', arguments: '{}' },
      }),
      activePresenter,
    );
    const omitted = projector.project(
      sessionEvent({
        type: 'tool/result',
        seq: 2,
        data: {
          turn: 1,
          step: 1,
          message: {
            id: 'res-u1',
            role: 'tool',
            toolCallId: 'u1',
            source: { kind: 'tool', callId: 'u1' },
            content: [{ type: 'text', text: 'ok' }],
          },
        },
      }),
      activePresenter,
    );
    assert.equal(
      'isError' in (omitted.payload as object),
      false,
      `usePresenter=${usePresenter}: omitted message.isError must not fabricate false`,
    );

    // 2. Explicit message.isError: false -> preserved as false.
    projector.project(
      sessionEvent({
        type: 'tool/call',
        seq: 3,
        data: { turn: 1, step: 1, callId: 'ok1', name: 'read', arguments: '{}' },
      }),
      activePresenter,
    );
    const explicitFalse = projector.project(
      sessionEvent({
        type: 'tool/result',
        seq: 4,
        data: {
          turn: 1,
          step: 1,
          message: {
            id: 'res-ok1',
            role: 'tool',
            toolCallId: 'ok1',
            isError: false,
            source: { kind: 'tool', callId: 'ok1' },
            content: [{ type: 'text', text: 'ok' }],
          },
        },
      }),
      activePresenter,
    );
    assert.equal((explicitFalse.payload as { isError?: boolean }).isError, false);

    // 3. Explicit message.isError: true -> preserved as true.
    projector.project(
      sessionEvent({
        type: 'tool/call',
        seq: 5,
        data: { turn: 1, step: 1, callId: 'err1', name: 'read', arguments: '{}' },
      }),
      activePresenter,
    );
    const explicitTrue = projector.project(
      sessionEvent({
        type: 'tool/result',
        seq: 6,
        data: {
          turn: 1,
          step: 1,
          message: {
            id: 'res-err1',
            role: 'tool',
            toolCallId: 'err1',
            isError: true,
            source: { kind: 'tool', callId: 'err1' },
            content: [{ type: 'text', text: 'boom' }],
          },
        },
      }),
      activePresenter,
    );
    assert.equal((explicitTrue.payload as { isError?: boolean }).isError, true);

    // 4. Omitted message.isError + reliable event-level error -> isError: true.
    projector.project(
      sessionEvent({
        type: 'tool/call',
        seq: 7,
        data: { turn: 1, step: 1, callId: 'evErr1', name: 'read', arguments: '{}' },
      }),
      activePresenter,
    );
    const eventErr = projector.project(
      sessionEvent({
        type: 'tool/result',
        seq: 8,
        data: {
          turn: 1,
          step: 1,
          message: {
            id: 'res-evErr1',
            role: 'tool',
            toolCallId: 'evErr1',
            source: { kind: 'tool', callId: 'evErr1' },
            content: [{ type: 'text', text: 'failed' }],
          },
          error: { name: 'ToolExecError', message: 'disk full' },
        },
      }),
      activePresenter,
    );
    assert.equal((eventErr.payload as { isError?: boolean }).isError, true);
  }

  // Presenter compatibility boolean still receives strict boolean values.
  assert.deepEqual(seenIsError, [false, false, true, true]);
});
