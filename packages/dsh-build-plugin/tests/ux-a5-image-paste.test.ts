/**
 * acceptance: image paste + large text paste chip (
 * 执行合同 docs/Reference/input.md).
 *
 * TS 侧覆盖（Rust composer 侧行为由 crates/dsh-build-tui/tests/ux_a5_paste.rs
 * 钉位）：
 * - attachments 句柄获取与未组合降级：`ctx.get('attachments')` 缺失 → 降级为
 *   纯文本提交（grok 同款）+ `command_result` 可见（不阻断提交）；
 * - admitEncodedImages 调用参数：EncodedImageAttachment 形状（mediaType/data/
 *   name?，name 缺省不携带）、批次保序；
 * - 消息内容块组装：image 内容块在前、text 块在后；空文本只发 image 块；
 * - 限额/错误可见呈现：admission 拒绝（AttachmentError code 形状）→
 *   command_result 通知 + 本次消息不发送（绝不静默降级为纯文本）；
 * - user_message 投影：带图消息在时间线可见（`[Image N]` 标记按块序）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { submitWithImages } from '../src/attachments.js';
import type { AdmittedImageRefLike, AttachmentStoreLike } from '../src/attachments.js';
import { PresentationProjector } from '../src/projection.js';

const REF: AdmittedImageRefLike = {
  attachmentId: 'sha256:abc',
  mediaType: 'image/png',
  bytes: 70,
  width: 1,
  height: 1,
};

function harness() {
  const calls: {
    admitInputs?: readonly unknown[];
    storeInputs?: readonly unknown[];
    storeInput?: unknown;
    submittedContent?: unknown[];
    submittedMeta?: Record<string, unknown>;
    notices: string[];
    logs: string[];
  } = { notices: [], logs: [] };
  const store: AttachmentStoreLike = {
    saveImages: async (inputs) => {
      calls.storeInputs = inputs;
      return [REF];
    },
  };
  const admit = async (
    attachments: AttachmentStoreLike,
    images: readonly { mediaType: string; data: string; name?: string }[],
  ) => {
    calls.storeInput = attachments;
    calls.admitInputs = images;
    return attachments.saveImages([]);
  };
  return {
    calls,
    store,
    admit,
    submit: (content: unknown[], meta?: Record<string, unknown>) => {
      calls.submittedContent = content;
      calls.submittedMeta = meta;
    },
    notify: (text: string) => calls.notices.push(text),
    log: (line: string) => calls.logs.push(line),
  };
}

function sessionEvent(type: string, seq: number, data: unknown) {
  return {
    type,
    seq,
    time: seq,
    data,
    surfaceOp: 'append',
  } as Parameters<PresentationProjector['project']>[0];
}

test('store missing: degrades to a text-only submit and says so', async () => {
  const h = harness();
  const outcome = await submitWithImages({
    store: undefined,
    admit: h.admit,
    submit: h.submit,
    text: '看看这张图',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
    notify: h.notify,
    log: h.log,
  });
  assert.equal(outcome.kind, 'degraded');
  assert.equal(outcome.kind === 'degraded' && outcome.textSent, true, 'the text was delivered');
  assert.equal(h.calls.submittedContent?.length, 1, 'text-only content');
  assert.deepEqual(h.calls.submittedContent?.[0], { type: 'text', text: '看看这张图' });
  assert.equal(h.calls.notices.length, 1, 'the downgrade is visible');
  assert.match(h.calls.notices[0]!, /附件服务未组合/);
  assert.match(h.calls.notices[0]!, /图片未发送/, 'the notice is about the images, not a false send claim');
  assert.match(h.calls.notices[0]!, /恢复图片草稿/, 'the unsent chips are kept for the user');
});

test('store missing: a declined text hop is dropped and claims no send', async () => {
  const h = harness();
  const outcome = await submitWithImages({
    store: undefined,
    admit: h.admit,
    submit: () => false,
    text: '看看这张图',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
    notify: h.notify,
    log: h.log,
  });
  assert.equal(outcome.kind, 'dropped');
  assert.equal(h.calls.notices.length, 0, 'nothing was sent, so no degradation notice');
});

test('store missing with an image-only draft: nothing is submitted, still visible', async () => {
  const h = harness();
  const outcome = await submitWithImages({
    store: undefined,
    admit: h.admit,
    submit: h.submit,
    text: '',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
    notify: h.notify,
    log: h.log,
  });
  assert.equal(outcome.kind, 'degraded');
  assert.equal(outcome.kind === 'degraded' && outcome.textSent, false, 'nothing was delivered');
  assert.equal(h.calls.submittedContent, undefined, 'no silent text-only message');
  assert.equal(h.calls.notices.length, 1, 'the non-send is visible');
  assert.match(h.calls.notices[0]!, /附件服务未组合/);
  assert.match(h.calls.notices[0]!, /图片未发送/);
  assert.match(h.calls.notices[0]!, /恢复图片草稿/);
  assert.doesNotMatch(h.calls.notices[0]!, /已降级为纯文本提交/, 'no false text-send claim');
});

test('store missing: real composer image-only text is chip anchors, not prose', async () => {
  const h = harness();
  // The Rust composer keeps the chip anchor in the outgoing text; with no
  // typed prose this must still classify as image-only and send nothing.
  const outcome = await submitWithImages({
    store: undefined,
    admit: h.admit,
    submit: h.submit,
    text: '[Image #1] ',
    images: [{ mediaType: 'image/png', data: 'aGk=', displayNumber: 1, tokenOrdinal: 0 }],
    notify: h.notify,
    log: h.log,
  });
  assert.equal(outcome.kind, 'degraded');
  assert.equal(outcome.kind === 'degraded' && outcome.textSent, false, 'no phantom text message');
  assert.equal(h.calls.submittedContent, undefined, 'anchors alone are not prose');
  assert.match(h.calls.notices[0]!, /图片未发送/);
  assert.doesNotMatch(h.calls.notices[0]!, /已降级为纯文本提交/, 'no false text-send claim');
});

test('store missing: anchors plus prose still sends the user text', async () => {
  const h = harness();
  const outcome = await submitWithImages({
    store: undefined,
    admit: h.admit,
    submit: h.submit,
    text: '[Image #1] 看图',
    images: [{ mediaType: 'image/png', data: 'aGk=', displayNumber: 1, tokenOrdinal: 0 }],
    notify: h.notify,
    log: h.log,
  });
  assert.equal(outcome.kind, 'degraded');
  assert.equal(outcome.kind === 'degraded' && outcome.textSent, true, 'prose was delivered');
  assert.deepEqual(h.calls.submittedContent, [{ type: 'text', text: '[Image #1] 看图' }]);
});

test('admit receives EncodedImageAttachment payloads in chip order (name omitted when absent)', async () => {
  const h = harness();
  const outcome = await submitWithImages({
    store: h.store,
    admit: h.admit,
    submit: h.submit,
    text: 'caption',
    images: [
      { mediaType: 'image/png', data: 'aGk=' },
      { mediaType: 'image/jpeg', data: 'aGk=', name: 'photo.jpg' },
    ],
    notify: h.notify,
    log: h.log,
  });
  assert.equal(outcome.kind, 'submitted');
  assert.deepEqual(h.calls.admitInputs, [
    { mediaType: 'image/png', data: 'aGk=' },
    { mediaType: 'image/jpeg', data: 'aGk=', name: 'photo.jpg' },
  ]);
  assert.equal(h.calls.storeInput, h.store, 'the composed store handle is what admission gets');
});

test('content blocks assemble image-first, text-last', async () => {
  const h = harness();
  await submitWithImages({
    store: h.store,
    admit: h.admit,
    submit: h.submit,
    text: '看看',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
    notify: h.notify,
    log: h.log,
  });
  assert.deepEqual(h.calls.submittedContent, [
    { type: 'image', attachment: REF },
    { type: 'text', text: '看看' },
  ]);
});

test('composer image identity rides normal UserMessage meta, never content', async () => {
  const h = harness();
  await submitWithImages({
    store: h.store,
    admit: h.admit,
    submit: h.submit,
    text: 'literal [Image #2] and the chip [Image #2]',
    images: [{ mediaType: 'image/png', data: 'aGk=', displayNumber: 2, tokenOrdinal: 1 }],
    notify: h.notify,
    log: h.log,
  });
  assert.deepEqual(h.calls.submittedMeta, {
    'dsh-build/composer': {
      version: 1,
      images: [{ blockIndex: 0, displayNumber: 2, tokenOrdinal: 1 }],
    },
  });
  assert.deepEqual(h.calls.submittedContent, [
    { type: 'image', attachment: REF },
    { type: 'text', text: 'literal [Image #2] and the chip [Image #2]' },
  ]);
});

test('missing producer identity omits meta instead of inventing one', async () => {
  const h = harness();
  await submitWithImages({
    store: h.store,
    admit: h.admit,
    submit: h.submit,
    text: 'caption',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
    notify: h.notify,
    log: h.log,
  });
  assert.equal(h.calls.submittedMeta, undefined);
});

test('an image-only message carries exactly its image blocks', async () => {
  const h = harness();
  await submitWithImages({
    store: h.store,
    admit: h.admit,
    submit: h.submit,
    text: '',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
    notify: h.notify,
    log: h.log,
  });
  assert.deepEqual(h.calls.submittedContent, [{ type: 'image', attachment: REF }]);
});

test('admission refusal is visible and the message is NOT sent', async () => {
  const h = harness();
  const outcome = await submitWithImages({
    store: h.store,
    admit: async () => {
      // AttachmentError 的形状（code 路由，非原型链——见 dsh-attachment 合同）。
      const error = new Error('Image exceeds the configured byte limit.') as Error & {
        code: string;
      };
      error.code = 'IMAGE_TOO_LARGE';
      throw error;
    },
    submit: h.submit,
    text: '看看',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
    notify: h.notify,
    log: h.log,
  });
  assert.equal(outcome.kind, 'rejected');
  assert.equal(h.calls.submittedContent, undefined, 'nothing is sent on refusal');
  assert.match(h.calls.notices[0]!, /IMAGE_TOO_LARGE/);
  assert.match(h.calls.notices[0]!, /本次消息未发送/);
});

test('unknown admission errors surface as ATTACHMENT_ERROR, never silently', async () => {
  const h = harness();
  const outcome = await submitWithImages({
    store: h.store,
    admit: async () => {
      throw new Error('storage blew up');
    },
    submit: h.submit,
    text: '看看',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
    notify: h.notify,
    log: h.log,
  });
  assert.equal(outcome.kind, 'rejected');
  assert.match(h.calls.notices[0]!, /ATTACHMENT_ERROR/);
});

test('a declining submit callback yields a dropped outcome (nothing counts as sent)', async () => {
  // (teardown/admission race): the delivery hop re-checks liveness AFTER
  // admission and declines by returning `false` — the outcome is `dropped`,
  // so the caller never treats the message as sent (the production wiring
  // declines exactly when `live()` is false, so `agent.followup` is not
  // called; that path is pinned in tests/submit-lane.test.ts).
  const h = harness();
  const attempts: unknown[][] = [];
  const outcome = await submitWithImages({
    store: h.store,
    admit: h.admit,
    submit: (content) => {
      attempts.push(content);
      return false; // the agent went away during admission
    },
    text: '看看',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
    notify: h.notify,
    log: h.log,
  });
  assert.equal(outcome.kind, 'dropped');
  assert.equal(attempts.length, 1, 'the delivery hop decides once');
});

test('user_message projection renders image blocks as ordered [Image N] markers', () => {
  const projector = new PresentationProjector();
  const event = sessionEvent('user/message', 3, {
    id: 'u1',
    role: 'user',
    content: [
      { type: 'text', text: '第一张 ' },
      { type: 'image', attachment: REF },
      { type: 'text', text: ' 第二张对照' },
      { type: 'image', attachment: { ...REF, attachmentId: 'sha256:def' } },
    ],
    source: { kind: 'user' },
  });
  const projected = projector.project(event);
  assert.equal(projected.kind, 'user_message');
  assert.deepEqual(projected.payload, {
    id: 'u1',
    content: '第一张 [Image 1] 第二张对照[Image 2]',
    // the durable producer origin is preserved verbatim.
    source: { kind: 'user' },
    // complete original content blocks/source for the Debug Viewer.
    raw: {
      id: 'u1',
      role: 'user',
      content: [
        { type: 'text', text: '第一张 ' },
        { type: 'image', attachment: REF },
        { type: 'text', text: ' 第二张对照' },
        { type: 'image', attachment: { ...REF, attachmentId: 'sha256:def' } },
      ],
      source: { kind: 'user' },
    },
  });
});

test('image-only user messages stay visible in the timeline', () => {
  const projector = new PresentationProjector();
  const event = sessionEvent('user/message', 4, {
    id: 'u2',
    role: 'user',
    content: [{ type: 'image', attachment: REF }],
    source: { kind: 'user' },
  });
  const projected = projector.project(event);
  assert.deepEqual(projected.payload, {
    id: 'u2',
    content: '[Image 1]',
    source: { kind: 'user' },
    raw: {
      id: 'u2',
      role: 'user',
      content: [{ type: 'image', attachment: REF }],
      source: { kind: 'user' },
    },
  });
});

test('text-only user messages keep the old projection path', () => {
  const projector = new PresentationProjector();
  const event = sessionEvent('user/message', 5, {
    id: 'u3',
    role: 'user',
    content: [{ type: 'text', text: '普通文本' }],
    source: { kind: 'user' },
  });
  const projected = projector.project(event);
  // the complete original message data rides beside the flattened text
  // for the Debug Viewer; the Session Log stays authoritative.
  assert.deepEqual(projected.payload, {
    id: 'u3',
    content: '普通文本',
    source: { kind: 'user' },
    raw: {
      id: 'u3',
      role: 'user',
      content: [{ type: 'text', text: '普通文本' }],
      source: { kind: 'user' },
    },
  });
});

test('a file-only user message keeps its attachment name in the timeline', () => {
  const event = sessionEvent('user/message', 6, {
    id: 'file-only',
    role: 'user',
    content: [{ type: 'file', attachment: { attachmentId: 'fixture', name: '说明.txt', bytes: 12 } }],
    source: { kind: 'user' },
  });
  const result = new PresentationProjector().project(event);
  assert.equal(result.kind, 'user_message');
  assert.equal((result.payload as { content: string }).content, '[📎 说明.txt]');
});
