import { test } from 'node:test';
import assert from 'node:assert/strict';

import { EventBatcher } from '../src/batcher.js';
import type { Logger } from '@deepseek-ai/cordis';
import type { PresentationEvent } from '../src/types.js';

const event: PresentationEvent = {
  seq: 0,
  kind: 'user_message',
  payload: { content: 'durable' },
};

test('EventBatcher delivers a quiet tail without a later push', async () => {
  const delivered: PresentationEvent[][] = [];
  const logger = { error() {} } as unknown as Logger;
  const batcher = new EventBatcher((batch) => delivered.push(batch), 5, logger);

  batcher.push(event);
  await new Promise((resolve) => setTimeout(resolve, 25));

  assert.deepEqual(delivered, [[event]], 'the final quiet batch must flush on its own timer');
  batcher.close();
});

test('EventBatcher restores a batch when native pushEvents throws', () => {
  let attempts = 0;
  const delivered: PresentationEvent[][] = [];
  const logger = { error() {} } as unknown as Logger;
  const batcher = new EventBatcher((batch) => {
    attempts += 1;
    if (attempts === 1) throw new Error('queue closed');
    delivered.push(batch);
  }, 1_000, logger);

  batcher.push(event);
  batcher.flush();
  assert.equal(attempts, 1);
  batcher.flush();
  assert.equal(attempts, 2);
  assert.deepEqual(delivered, [[event]]);
  batcher.close();
});

test('EventBatcher does not retry after close when native pushEvents throws', async () => {
  let attempts = 0;
  const logger = { error() {} } as unknown as Logger;
  const batcher = new EventBatcher(() => {
    attempts += 1;
    throw new Error('queue closed');
  }, 1, logger);

  batcher.push(event);
  batcher.close();
  await new Promise((resolve) => setTimeout(resolve, 10));
  assert.equal(attempts, 1);
});
