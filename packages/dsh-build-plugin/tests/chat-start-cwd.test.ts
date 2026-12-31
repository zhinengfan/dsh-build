/**
 * acceptance: the `chat_start` control payload carries the session cwd
 * as an optional presentation string (a plain string, never a
 * Cordis Context or DSH service object), plus the optionally-composed
 * attachment store's runtime image limits (`imageLimits` — presentation
 * numbers; the official DSH admission stays the authoritative gate). The Rust
 * side consumes the cwd as the base for local `!` path completion and the
 * limits as the composer image preflight; both chat entry paths (picker and
 * direct resume) emit the same event shape.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { chatStartEvent } from '../src/index.js';
import { attachmentImageLimits } from '../src/attachments.js';
import type { AttachmentStoreLike, ImageLimitsPayload } from '../src/attachments.js';
import { RESYNC_CONTROL_SEQ } from '../src/types.js';

// round 2: pin the timezone so the assertions below can
// check the EXACT `getTimezoneOffset()` value instead of echoing the same
// expression the implementation uses (a tautology that even a sign flip
// would pass). Node 24 / macOS honors a mid-process TZ set (verified on this
// machine): Etc/GMT-8 = UTC+8 → getTimezoneOffset() === -480, i.e.
// minutes BEHIND UTC (the contract's pinned semantics — see).
process.env.TZ = 'Etc/GMT-8';

test('chat_start payload carries the session cwd when known', () => {
  const event = chatStartEvent('session-1', '/repo/dsh-build');
  assert.equal(event.kind, 'chat_start');
  assert.equal(event.control, true);
  assert.equal(event.seq, RESYNC_CONTROL_SEQ);
  assert.deepEqual(event.payload, {
    sessionId: 'session-1',
    cwd: '/repo/dsh-build',
    // host timezone offset (JS getTimezoneOffset semantics) for the
    // TUI's timestamp rendering — always present, number, integer.
    tzOffsetMinutes: -480,
  });
  // round 2: exact-value pin under the fixed TZ —
  // UTC+8 must read -480 (minutes BEHIND UTC), not -420 and not +480; a
  // sign-flip regression in the implementation now fails here instead of
  // passing a tautology.
  assert.equal(event.payload.tzOffsetMinutes, -480);
});

test('chat_start payload omits cwd when the session header has none', () => {
  const event = chatStartEvent('session-2', undefined);
  assert.deepEqual(event.payload, {
    sessionId: 'session-2',
    tzOffsetMinutes: -480,
  });
  assert.equal('cwd' in event.payload, false, 'no empty-string cwd key');
});

test('chat_start payload carries runtime image limits when composed', () => {
  const limits: ImageLimitsPayload = { maxImageBytes: 20971520, maxImagesPerMessage: 20 };
  const event = chatStartEvent('session-3', '/repo', limits);
  assert.deepEqual(event.payload, {
    sessionId: 'session-3',
    cwd: '/repo',
    imageLimits: limits,
    tzOffsetMinutes: -480,
  });
});

test('attachmentImageLimits reads the store face and validates it', () => {
  const store = { saveImages: async () => [] } as unknown as AttachmentStoreLike;
  const withLimits = { ...store, imageLimits: { maxImageBytes: 4096, maxImagesPerMessage: 2 } };
  assert.deepEqual(attachmentImageLimits(withLimits as AttachmentStoreLike), {
    maxImageBytes: 4096,
    maxImagesPerMessage: 2,
  });
  // 未组合 / 面缺失 / 面畸形 → undefined（终端跳过预检）。
  assert.equal(attachmentImageLimits(undefined), undefined);
  for (const value of [0, -1, Infinity, NaN, 1.5, Number.MAX_SAFE_INTEGER + 1, '1', null, undefined]) {
    for (const key of ['maxImageBytes', 'maxImagesPerMessage']) {
      assert.equal(attachmentImageLimits({ ...withLimits, imageLimits: { ...withLimits.imageLimits, [key]: value } } as AttachmentStoreLike), undefined);
    }
  }
  assert.equal(
    attachmentImageLimits({ saveImages: async () => [] } as AttachmentStoreLike),
    undefined,
  );
  assert.equal(
    attachmentImageLimits({ ...store, imageLimits: {} } as AttachmentStoreLike),
    undefined,
  );
  assert.equal(
    attachmentImageLimits({
      ...store,
      imageLimits: { maxImageBytes: -1, maxImagesPerMessage: 20 },
    } as AttachmentStoreLike),
    undefined,
  );
});

test('chat_start carries the new fork source separately from stored lineage', () => {
  const source = { id: 'source-1', title: 'Source' };
  const created = chatStartEvent('fork', '/repo', undefined, undefined, undefined, undefined, source, 61);
  assert.deepEqual(created.payload.branchSource, source);
  assert.equal(created.payload.replayThroughSeq, 61);
  assert.equal(created.payload.parentSession, undefined);

  const reopened = chatStartEvent('fork', '/repo', undefined, undefined, undefined, undefined, undefined, 61, 0);
  assert.equal(reopened.payload.branchSource, undefined);
  assert.equal(reopened.payload.replayThroughSeq, 61);
  assert.equal(reopened.payload.generation, 0);

  const legacy = chatStartEvent('legacy', '/repo', undefined, { parentSession: 'parent-1', parentTitle: 'Parent' });
  assert.equal(legacy.payload.parentSession, 'parent-1');
  assert.equal(legacy.payload.parentTitle, 'Parent');
  assert.equal(legacy.payload.branchSource, undefined);
});
