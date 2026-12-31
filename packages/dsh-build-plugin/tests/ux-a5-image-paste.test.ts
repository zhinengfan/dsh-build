/**
 * acceptance: image paste + large text paste chip (
 * 执行合同 docs/Reference/input.md).
 *
 * TS 侧覆盖（Rust composer 侧行为由 crates/dsh-build-tui/tests/ux_a5_paste.rs
 * 钉位）：
 * - 附件服务缺失时保留整份草稿，显式只发文字才拆出正文。
 * - admitEncodedImages 调用参数：EncodedImageAttachment 形状（mediaType/data/
 *   name?，name 缺省不携带）、批次保序；
 * - 消息内容块组装：image 内容块在前、text 块在后；空文本只发 image 块；
 * - 限额/错误可见呈现：admission 拒绝（AttachmentError code 形状）→
 *   command_result 通知 + 本次消息不发送（绝不静默降级为纯文本）；
 * - user_message 投影：带图消息在时间线可见（`[Image N]` 标记按块序）。
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { createRequire } from 'node:module';
import { mkdtemp, rm, stat } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { crc32, deflateSync } from 'node:zlib';
import { Context } from '@deepseek-ai/cordis';
import { admitEncodedImages, type AttachmentStore } from '@deepseek-ai/dsh-attachment';
import { setUiLocale } from '../src/i18n.js';
import { attachmentImageLimits, submitWithImages } from '../src/attachments.js';
import type { AdmittedImageRefLike, AttachmentStoreLike } from '../src/attachments.js';
import { foldTurnCopyText, PresentationProjector } from '../src/projection.js';

setUiLocale('zh');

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
      return inputs.map(() => REF);
    },
  };
  const admit = async (
    attachments: AttachmentStoreLike,
    images: readonly { mediaType: string; data: string; name?: string }[],
  ) => {
    calls.storeInput = attachments;
    calls.admitInputs = images;
    return attachments.saveImages(images);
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

test('store missing: keep the full draft, with no automatic text fallback', async () => {
  const h = harness();
  const outcome = await submitWithImages({
    ...h, store: undefined, text: '看看这张图',
    images: [{ mediaType: 'image/png', data: 'aGk=' }],
  });
  assert.equal(outcome.kind, 'unavailable');
  assert.equal(outcome.kind === 'unavailable' && outcome.canSendText, true);
  assert.equal(h.calls.submittedContent, undefined);
  assert.equal(h.calls.admitInputs, undefined);
  assert.equal(h.calls.notices.length, 1);
  assert.match(h.calls.notices[0]!, /附件服务不可用/);
  assert.match(h.calls.notices[0]!, /图片未发送/);
  assert.match(h.calls.notices[0]!, /整份草稿已保留/);
});

test('store missing: a declined text hop is dropped and claims no send', async () => {
  const h = harness();
  const outcome = await submitWithImages({
    store: undefined,
    admit: h.admit,
    submit: () => false,
    textOnly: true,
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
  assert.equal(outcome.kind, 'unavailable');
  assert.equal(outcome.kind === 'unavailable' && outcome.canSendText, false, 'nothing was delivered');
  assert.equal(h.calls.submittedContent, undefined, 'no silent text-only message');
  assert.equal(h.calls.notices.length, 1, 'the non-send is visible');
  assert.match(h.calls.notices[0]!, /附件服务不可用/);
  assert.match(h.calls.notices[0]!, /图片未发送/);
  assert.match(h.calls.notices[0]!, /整份草稿已保留/);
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
  assert.equal(outcome.kind, 'unavailable');
  assert.equal(outcome.kind === 'unavailable' && outcome.canSendText, false, 'no phantom text message');
  assert.equal(h.calls.submittedContent, undefined, 'anchors alone are not prose');
  assert.match(h.calls.notices[0]!, /图片未发送/);
  assert.doesNotMatch(h.calls.notices[0]!, /已降级为纯文本提交/, 'no false text-send claim');
});

test('explicit text only strips the exact chip and keeps literal lookalikes', async () => {
  const h = harness();
  const outcome = await submitWithImages({
    ...h, store: undefined, textOnly: true,
    text: '[Image #1] is literal. [Image #1]看图',
    images: [{ mediaType: 'image/png', data: 'aGk=', displayNumber: 1, tokenOrdinal: 1 }],
  });
  assert.equal(outcome.kind, 'text-only');
  assert.deepEqual(h.calls.submittedContent, [{ type: 'text', text: '[Image #1] is literal. 看图' }]);
  assert.equal(h.calls.admitInputs, undefined);
  assert.match(h.calls.notices[0]!, /图片仍在原记录/);
});

test('even an explicit text choice cannot send a phantom message for an image-only draft', async () => {
  const h = harness();
  const outcome = await submitWithImages({ ...h, store: undefined, textOnly: true,
    text: '[Image #1] ', images: [{ mediaType: 'image/png', data: 'aGk=', displayNumber: 1, tokenOrdinal: 0 }],
  });
  assert.equal(outcome.kind, 'unavailable');
  assert.equal(h.calls.submittedContent, undefined);
});

test('incomplete admission never silently loses one image or sends text', async () => {
  const h = harness();
  const outcome = await submitWithImages({ ...h, admit: async () => [REF], text: 'both',
    images: [1, 2].map(() => ({ mediaType: 'image/png', data: 'aGk=' })),
  });
  assert.equal(outcome.kind, 'rejected');
  assert.equal(h.calls.submittedContent, undefined);
  assert.match(h.calls.notices[0]!, /未返回全部图片/);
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

function longPng(): Buffer {
  const chunk = (name: string, data: Buffer) => {
    const bytes = Buffer.alloc(data.length + 12);
    bytes.writeUInt32BE(data.length);
    bytes.write(name, 4, 'ascii');
    data.copy(bytes, 8);
    bytes.writeUInt32BE(crc32(bytes.subarray(4, -4)), bytes.length - 4);
    return bytes;
  };
  const width = 720, height = 11000;
  const header = Buffer.alloc(13);
  header.writeUInt32BE(width);
  header.writeUInt32BE(height, 4);
  header.set([8, 2], 8);
  return Buffer.concat([
    Buffer.from('89504e470d0a1a0a', 'hex'), chunk('IHDR', header),
    chunk('IDAT', deflateSync(Buffer.alloc((1 + 3 * width) * height), { level: 0 })),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

test('RC2 admits and normalizes a long PNG above 20 MiB without published limits and reports a real refusal', async t => {
  const host = createRequire(resolve('../../scripts/host/package.json'));
  const { LocalAttachmentStore } = await import(host.resolve('@deepseek-ai/dsh-attachment-local')) as {
    LocalAttachmentStore: new (ctx: Context, options: { dshHome: string; maxImageBytes?: number }) => AttachmentStore;
  };
  const dshHome = await mkdtemp(join(tmpdir(), 'dsh-image-'));
  t.after(() => rm(dshHome, { recursive: true, force: true }));
  const source = longPng();
  assert.ok(source.length > 20 * 1024 * 1024);
  const images = [{ mediaType: 'image/png', data: source.toString('base64'), displayNumber: 1, tokenOrdinal: 0 }];
  for (const refuse of [false, true]) {
    const ctx = new Context();
    t.after(() => ctx.fiber.dispose());
    const service = new LocalAttachmentStore(ctx, { dshHome, ...(refuse ? { maxImageBytes: 1024 } : {}) });
    const store: AttachmentStoreLike = { saveImages: service.saveImages.bind(service) as AttachmentStoreLike['saveImages'] };
    assert.equal(attachmentImageLimits(store), undefined);
    const h = harness();
    const result = await submitWithImages({ ...h, store, images, text: 'before [Image #1] after',
      admit: admitEncodedImages as unknown as Parameters<typeof submitWithImages>[0]['admit'],
    });
    if (refuse) {
      assert.equal(result.kind, 'rejected');
      assert.equal(h.calls.submittedContent, undefined);
      assert.match(result.reason, /IMAGE_TOO_LARGE/);
      assert.ok(h.calls.notices[0]!.includes(result.reason.split(': ').slice(1).join(': ')));
      t.diagnostic(result.reason);
    } else {
      assert.equal(result.kind, 'submitted');
      const [image, text] = h.calls.submittedContent!;
      assert.deepEqual(text, { type: 'text', text: 'before [Image #1] after' });
      const ref = (image as { attachment: Parameters<AttachmentStore['readImage']>[0] }).attachment;
      assert.ok(ref.height < 11000 && ref.width > 0 && ref.height > ref.width);
      assert.ok(ref.bytes < source.length);
      const path = service.imageHostPath(ref);
      assert.ok(path && path.startsWith(dshHome));
      assert.equal((await stat(path)).mode & 0o777, 0o400, 'the committed RC2 object is private and read-only');
      t.diagnostic(JSON.stringify({ original: source.length, stored: ref.bytes, width: ref.width, height: ref.height }));
    }
  }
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

test('composer projection preserves literals and uses block identity for live offload, replay and copy', () => {
  const content = [
    { type: 'text', text: 'literal [Image #7] ' },
    { type: 'image', attachment: { ...REF, name: 'four.png' } },
    { type: 'text', text: '[Image #7] oo ' },
    { type: 'image', attachment: { ...REF, name: 'seven.png' } },
    { type: 'text', text: '[Image #4] [Image #7]' },
  ];
  const meta = { 'dsh-build/composer': { version: 1, images: [
    { blockIndex: 3, displayNumber: 7, tokenOrdinal: 1 },
    { blockIndex: 1, displayNumber: 4, tokenOrdinal: 0 },
  ] } };
  const start = sessionEvent('turn/start', 1, { turn: 1 });
  const message = sessionEvent('user/message', 2, { content, meta, source: { kind: 'user' } });
  const offload = sessionEvent('image/offload', 3, { targets: [{ seq: 2, imageIndexes: [1] }] });
  const original = structuredClone(message.data);
  const before = 'literal [Image #7] [Image #7] oo [Image #4] [Image #7]';
  const after = 'literal [Image #7] [Image #7 · 已卸载 · seven.png] oo [Image #4] [Image #7]';
  const live = new PresentationProjector();
  assert.equal((live.project(message).payload as { content: string }).content, before);
  assert.equal(foldTurnCopyText([start, message], 1), before);
  live.project(offload);
  assert.deepEqual(live.drainDeferredUserUpdates().map(e => e.payload), [{ seq: 2, content: after }]);
  live.project(offload);
  assert.deepEqual(live.drainDeferredUserUpdates(), []);
  const replay = new PresentationProjector();
  const [projected] = replay.fold([message, offload]);
  assert.equal((projected!.payload as { content: string }).content, after);
  assert.deepEqual(replay.drainDeferredUserUpdates(), []);
  assert.equal(foldTurnCopyText([start, message, offload], 1), after);
  assert.deepEqual(message.data, original);
});

test('composer anchors appear once, with fallbacks for image-only and unowned text', () => {
  const image = { type: 'image', attachment: REF };
  const identity = { blockIndex: 0, displayNumber: 1, tokenOrdinal: 0 };
  const render = (text: string, images: unknown[], version = 1) => {
    const event = sessionEvent('user/message', 1, {
      content: [image, ...(text ? [{ type: 'text', text }] : [])],
      meta: { 'dsh-build/composer': { version, images } },
    });
    return (new PresentationProjector().project(event).payload as { content: string }).content;
  };
  assert.equal(render('[Image #1] oo', [identity]), '[Image #1] oo');
  assert.equal(render('[Image #1] ', [identity]), '[Image #1] ');
  assert.equal(render('', [{ ...identity, displayNumber: 9 }]), '[Image #9]');
  assert.equal(render('[Image #1]', [{ ...identity, tokenOrdinal: 1 }]), '[Image #1][Image #1]');
  for (const invalid of [null, { ...identity, blockIndex: 1 }, { ...identity, tokenOrdinal: -1 }]) {
    assert.equal(render('[Image #1]', [invalid]), '[Image 1][Image #1]');
  }
  assert.equal(render('[Image #1]', [identity], 2), '[Image 1][Image #1]');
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


test('a missing image reference identifies the original chip, even when the result has a hole', async () => {
  for (const refs of [[REF], [REF, { ...REF, attachmentId: '' }], [REF, { ...REF, height: 0 }], [REF, ,]]) {
    const h = harness();
    const result = await submitWithImages({ ...h, text: 'both [Image #7] [Image #4]',
      images: [7, 4].map(displayNumber => ({ displayNumber, tokenOrdinal: 0, mediaType: 'image/png', data: 'aGk=' })),
      admit: async () => refs as AdmittedImageRefLike[],
    });
    assert.equal(result.kind, 'rejected');
    assert.match(result.reason, /#4/);
    assert.doesNotMatch(result.reason, /#7/);
    assert.equal(h.calls.submittedContent, undefined);
  }
});

test('a structured host refusal preserves its actual code and message without copying the image to logs', async () => {
  const h = harness();
  const refusal = { code: 'IMAGE_DIMENSION_TOO_LARGE', message: 'This store accepts up to 16,384 pixels per edge.' };
  const result = await submitWithImages({ ...h, text: 'long', images: [{ mediaType: 'image/png', data: 'aGk=' }],
    admit: async () => { throw refusal; },
  });
  assert.equal(result.kind, 'rejected');
  assert.equal(result.reason, refusal.code + ': ' + refusal.message);
  assert.ok(h.calls.notices[0]?.includes(refusal.message));
  assert.equal(h.calls.submittedContent, undefined);
  assert.equal(h.calls.logs.some(line => line.includes('aGk=')), false);
});
