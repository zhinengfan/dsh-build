import { test } from 'node:test';
import assert from 'node:assert/strict';
import { validateShellEvent } from '../src/shell.js';
import { SHELL_EVENT_VERSION } from '../src/types.js';

function makeEvent(overrides: Record<string, unknown> = {}): unknown {
  return {
    version: SHELL_EVENT_VERSION,
    executionId: 'exec-1',
    submissionId: 'sub-1',
    command: 'echo hello',
    cwd: '/tmp',
    state: 'success',
    seq: 1,
    ...overrides,
  };
}

test('validate: valid success event passes', () => {
  const ev = validateShellEvent(makeEvent());
  assert.ok(ev !== null);
  assert.equal(ev!.state, 'success');
});

test('validate: wrong version returns null', () => {
  const ev = validateShellEvent(makeEvent({ version: 999 }));
  assert.equal(ev, null);
});

test('validate: missing executionId returns null', () => {
  const ev = validateShellEvent(makeEvent({ executionId: undefined }));
  assert.equal(ev, null);
});

test('validate: missing submissionId returns null', () => {
  const ev = validateShellEvent(makeEvent({ submissionId: undefined }));
  assert.equal(ev, null);
});

test('validate: empty submissionId returns null', () => {
  const ev = validateShellEvent(makeEvent({ submissionId: '' }));
  assert.equal(ev, null);
});

test('validate: non-string submissionId returns null', () => {
  const ev = validateShellEvent(makeEvent({ submissionId: 42 }));
  assert.equal(ev, null);
});

test('validate: non-string command returns null', () => {
  const ev = validateShellEvent(makeEvent({ command: 42 }));
  assert.equal(ev, null);
});

test('validate: unknown state returns null', () => {
  const ev = validateShellEvent(makeEvent({ state: 'flying' }));
  assert.equal(ev, null);
});

test('validate: non-numeric seq returns null', () => {
  const ev = validateShellEvent(makeEvent({ seq: 'one' }));
  assert.equal(ev, null);
});

test('validate: non-safe-integer seq returns null', () => {
  const ev = validateShellEvent(makeEvent({ seq: 1.5 }));
  assert.equal(ev, null);
});

test('validate: negative seq returns null', () => {
  const ev = validateShellEvent(makeEvent({ seq: -1 }));
  assert.equal(ev, null);
});

test('validate: non-object returns null', () => {
  assert.equal(validateShellEvent(null), null);
  assert.equal(validateShellEvent(42), null);
  assert.equal(validateShellEvent('str'), null);
});

test('validate: all valid states pass', () => {
  const states = ['queued', 'running', 'success', 'error', 'denied', 'cancelled', 'dropped'];
  for (const state of states) {
    const ev = validateShellEvent(makeEvent({ state }));
    assert.ok(ev !== null, `state ${state} should be valid`);
  }
});

test('validate: malformed sandbox returns null', () => {
  const ev = validateShellEvent(makeEvent({ sandbox: { mode: 42, denied: 'yes' } }));
  assert.equal(ev, null);
});

test('validate: valid sandbox passes', () => {
  const ev = validateShellEvent(makeEvent({ sandbox: { mode: 'workspace-write', denied: true } }));
  assert.ok(ev !== null);
});

test('validate: malformed stdoutTruncated returns null', () => {
  const ev = validateShellEvent(makeEvent({ stdoutTruncated: 'yes' }));
  assert.equal(ev, null);
});

test('validate: valid stdoutTruncated passes', () => {
  const ev = validateShellEvent(makeEvent({ stdoutTruncated: true, stdout: 'x' }));
  assert.ok(ev !== null);
});

test('validate: malformed exitCode (string) returns null', () => {
  const ev = validateShellEvent(makeEvent({ exitCode: '0' }));
  assert.equal(ev, null);
});

test('validate: non-finite exitCode returns null', () => {
  const ev = validateShellEvent(makeEvent({ exitCode: Infinity }));
  assert.equal(ev, null);
});

test('validate: non-safe-integer exitCode returns null', () => {
  const ev = validateShellEvent(makeEvent({ exitCode: 2 ** 53 }));
  assert.equal(ev, null);
});

test('validate: negative exitCode passes (upstream may use negative codes)', () => {
  const ev = validateShellEvent(makeEvent({ exitCode: -1 }));
  assert.ok(ev !== null);
});

test('validate: exitCode null passes', () => {
  const ev = validateShellEvent(makeEvent({ exitCode: null }));
  assert.ok(ev !== null);
});

test('validate: malformed signal returns null', () => {
  const ev = validateShellEvent(makeEvent({ signal: 42 }));
  assert.equal(ev, null);
});

test('validate: signal null passes', () => {
  const ev = validateShellEvent(makeEvent({ signal: null }));
  assert.ok(ev !== null);
});

test('validate: malformed timedOut returns null', () => {
  const ev = validateShellEvent(makeEvent({ timedOut: 'yes' }));
  assert.equal(ev, null);
});

test('validate: malformed errorMessage returns null', () => {
  const ev = validateShellEvent(makeEvent({ errorMessage: 42 }));
  assert.equal(ev, null);
});

test('validate: malformed errorCode returns null', () => {
  const ev = validateShellEvent(makeEvent({ errorCode: 42 }));
  assert.equal(ev, null);
});
