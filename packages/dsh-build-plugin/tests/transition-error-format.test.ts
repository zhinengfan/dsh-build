/**
 * formatter contract — bounded, cycle-safe cause/AggregateError rendering.
 * The ordinary no-cause Error output must remain exactly its stack.
 */
import { test } from 'node:test';
import assert from 'node:assert/strict';

import { describeTransitionError } from '../src/runtime/agent-transition.js';

const CLEANUP_CAUSE = Symbol.for('dsh-build.cleanup-cause');

test('ordinary no-cause Error formatting stays exactly the stack', () => {
  const error = new Error('plain boom');
  if (error.stack === undefined) return; // exotic runtime without stacks
  assert.equal(describeTransitionError(error), error.stack);
});

test('cause, AggregateError.errors and cleanup cause are rendered with host primary first', () => {
  const host = new Error('host boom');
  const hostCause = new Error('host inner cause');
  (host as Error & { cause?: unknown }).cause = hostCause;
  const cleanup = new Error('cleanup boom');
  Object.defineProperty(host, CLEANUP_CAUSE, { value: cleanup, configurable: true });

  const rendered = describeTransitionError(host);
  assert.match(rendered, /host boom/);
  assert.match(rendered, /\[cause\].*host inner cause/s);
  assert.match(rendered, /\[cleanup\].*cleanup boom/s);

  const aggregate = new AggregateError([host, cleanup], 'aggregate boom');
  const aggregateRendered = describeTransitionError(aggregate);
  assert.match(aggregateRendered, /aggregate boom/);
  assert.match(aggregateRendered, /\[aggregate\].*host boom/s);
  assert.match(aggregateRendered, /\[aggregate\].*cleanup boom/s);
});

test('cyclic causes and deep chains are bounded and safe', () => {
  const cyclic = new Error('cyclic boom');
  (cyclic as Error & { cause?: unknown }).cause = cyclic;
  const cyclicRendered = describeTransitionError(cyclic);
  assert.match(cyclicRendered, /cyclic boom/);
  assert.match(cyclicRendered, /\[circular cause\]/);

  let deep = new Error('deep 7');
  for (let level = 6; level >= 1; level -= 1) {
    const next = new Error(`deep ${level}`);
    (next as Error & { cause?: unknown }).cause = deep;
    deep = next;
  }
  const deepRendered = describeTransitionError(deep);
  assert.match(deepRendered, /deep 1/);
  assert.match(deepRendered, /\[depth limit\]/);
});

test('non-Error values format as their value; object causes are bounded', () => {
  assert.equal(describeTransitionError('string boom'), 'string boom');
  const host = new Error('host with object cause');
  (host as Error & { cause?: unknown }).cause = { code: 'E_X', detail: 'context' };
  const rendered = describeTransitionError(host);
  assert.match(rendered, /object cause/);
  assert.match(rendered, /code: E_X/);
  assert.match(rendered, /detail: context/);
});
