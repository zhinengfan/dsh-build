import { test } from 'node:test';
import assert from 'node:assert/strict';

import { claimCandidates, claimRecency, compareClaimOrder } from '../src/session-picker.js';
import { claimDraft } from '../src/runtime/draft-claim.js';
import type { PickerSession } from '../src/types.js';

const row = (over: Partial<PickerSession> & { sessionId: string }): PickerSession => ({ ...over });

test('claimCandidates：只选本 cwd 的草稿，归档与状态未知的行一律排除', () => {
  const rows: PickerSession[] = [
    row({ sessionId: 'draft-here', cwd: '/repo', draft: true, createdAt: 300 }),
    row({ sessionId: 'draft-elsewhere', cwd: '/other', draft: true, createdAt: 100 }),
    row({ sessionId: 'draft-archived', cwd: '/repo', draft: true, archived: true, createdAt: 100 }),
    row({ sessionId: 'real', cwd: '/repo', draft: false, createdAt: 400 }),
    row({ sessionId: 'unread', cwd: '/repo', createdAt: 500 }),
    row({ sessionId: 'no-cwd', draft: true, createdAt: 600 }),
  ];
  assert.deepEqual(
    claimCandidates(rows, '/repo').map((r) => r.sessionId),
    ['draft-here'],
    '只有本 cwd、未归档、已证实为空的草稿可被认领',
  );
  assert.deepEqual(claimCandidates(rows, undefined), [], 'cwd 未知 → 没有候选（绝不跨目录认领）');
  assert.deepEqual(claimCandidates(rows, ''), []);
});

test('claimCandidates：LRU 升序 = lastEventTime → createdAt 回退 → id tie-break', () => {
  const rows: PickerSession[] = [
    row({ sessionId: 'b-newest', cwd: '/r', draft: true, lastEventTime: 5000, createdAt: 10 }),
    // 没有事件时间戳 → 回退 createdAt（最久未用者在前）。
    row({ sessionId: 'c-createdAt', cwd: '/r', draft: true, createdAt: 1000 }),
    row({ sessionId: 'a-oldest', cwd: '/r', draft: true, lastEventTime: 900, createdAt: 9999 }),
    // 完全同键 → id 升序，保证顺序稳定。
    row({ sessionId: 'd-tie-2', cwd: '/r', draft: true, createdAt: 1000 }),
    row({ sessionId: 'd-tie-1', cwd: '/r', draft: true, createdAt: 1000 }),
  ];
  assert.deepEqual(
    claimCandidates(rows, '/r').map((r) => r.sessionId),
    ['a-oldest', 'c-createdAt', 'd-tie-1', 'd-tie-2', 'b-newest'],
    'recency 升序（最久未用优先），tie 由 id 决定',
  );
  // claimRecency 的回退语义单点化。
  assert.equal(claimRecency({ lastEventTime: 7, createdAt: 1 }), 7);
  assert.equal(claimRecency({ createdAt: 1 }), 1);
  assert.equal(claimRecency({}), 0);
});

test('compareClaimOrder 与列表顺序是两个不同比较器（同一输入给出相反关注点）', () => {
  const older = row({ sessionId: 'older', cwd: '/r', draft: true, lastEventTime: 100 });
  const newer = row({ sessionId: 'newer', cwd: '/r', draft: true, lastEventTime: 200 });
  assert.ok(compareClaimOrder(older, newer) < 0, '认领：最久未用优先');
  assert.deepEqual(
    claimCandidates([newer, older], '/r').map((r) => r.sessionId),
    ['older', 'newer'],
    '认领顺序与列表顺序（新到旧）是两个独立契约',
  );
});

test('claimDraft：第一份成功即停，后续候选不再尝试', async () => {
  const attempted: string[] = [];
  const outcome = await claimDraft(
    [{ sessionId: 'a' }, { sessionId: 'b' }, { sessionId: 'c' }],
    async ({ sessionId }) => {
      attempted.push(sessionId);
      return `handle-${sessionId}`;
    },
  );
  assert.deepEqual(outcome, { status: 'claimed', sessionId: 'a', value: 'handle-a' });
  assert.deepEqual(attempted, ['a'], '成功即停：后面的候选不该被触碰');
});

test('claimDraft：占用/读取失败 → 继续下一份，不回落创建', async () => {
  const attempted: string[] = [];
  const errors: unknown[] = [];
  const outcome = await claimDraft([{ sessionId: 'busy' }, { sessionId: 'torn' }], async ({ sessionId }) => {
    attempted.push(sessionId);
    const error = new Error(sessionId === 'busy' ? 'SessionAlreadyOwnedError' : 'torn log');
    errors.push(error);
    throw error;
  });
  assert.equal(outcome.status, 'exhausted');
  assert.deepEqual(attempted, ['busy', 'torn'], '逐份尝试直到候选穷尽');
  if (outcome.status !== 'exhausted') throw new Error('unreachable');
  assert.deepEqual(
    outcome.failures.map((f) => [f.sessionId, (f.error as Error).message]),
    [['busy', 'SessionAlreadyOwnedError'], ['torn', 'torn log']],
    '失败原因按候选归因保留（调用方据此写日志）',
  );
});

test('claimDraft：空候选 → exhausted 且不调用任何东西（新建由调用方决定）', async () => {
  let calls = 0;
  const outcome = await claimDraft([], async () => {
    calls += 1;
    return 'never';
  });
  assert.deepEqual(outcome, { status: 'exhausted', failures: [] });
  assert.equal(calls, 0, '没有候选就没有尝试 —— 也绝不会有隐式创建');
});

test('claimDraft：串行执行（前一次 settled 之后才开始下一次）', async () => {
  const events: string[] = [];
  let inFlight = false;
  const outcome = await claimDraft([{ sessionId: 'a' }, { sessionId: 'b' }], async ({ sessionId }) => {
    assert.equal(inFlight, false, `候选 ${sessionId} 在前一次未 settle 时被启动（租约冲突）`);
    inFlight = true;
    events.push(`start:${sessionId}`);
    await new Promise((resolve) => setTimeout(resolve, 5));
    events.push(`end:${sessionId}`);
    inFlight = false;
    throw new Error('occupied');
  });
  assert.equal(outcome.status, 'exhausted');
  assert.deepEqual(events, ['start:a', 'end:a', 'start:b', 'end:b'], '严格串行，无重叠尝试');
});

test('claimDraft：畸形候选（空 id）被跳过，不影响其它候选', async () => {
  const attempted: string[] = [];
  const outcome = await claimDraft([{ sessionId: '' }, { sessionId: 'ok' }], async ({ sessionId }) => {
    attempted.push(sessionId);
    return sessionId;
  });
  assert.deepEqual(outcome, { status: 'claimed', sessionId: 'ok', value: 'ok' });
  assert.deepEqual(attempted, ['ok']);
});
