import assert from 'node:assert/strict';
import { test } from 'node:test';

import { explicitResume } from '../src/runtime/team-session.js';

test('resume accepts either spelling with or without the Orca backend prefix', () => {
  assert.equal(explicitResume([]), undefined);
  for (const prefix of [[], ['--backend=dsh']]) {
    assert.equal(explicitResume([...prefix, '--resume', 'session-r']), 'session-r');
    assert.equal(explicitResume([...prefix, '--resume=session-r']), 'session-r');
  }
});

function rejects(args: string[]) {
  assert.throws(() => explicitResume(args, 'demo'), {
    message: 'Usage: dsh --profile demo --resume <session-id>',
  }, JSON.stringify(args));
}

test('only a single leading --backend=dsh followed by resume is allowed', () => {
  rejects(['--backend=dsh']);
  rejects(['--backend=other', '--resume', 'id']);
  rejects(['--backend', 'dsh', '--resume', 'id']);
  rejects(['--backend=dsh', '--backend=dsh', '--resume', 'id']);
  rejects(['--resume', 'id', '--backend=dsh']);
  rejects(['.']);
  rejects(['.', '--resume', 'id']);
});

test('resume rejects missing or malformed IDs and extra arguments', () => {
  for (const prefix of [[], ['--backend=dsh']]) {
    rejects([...prefix, '--resume']);
    rejects([...prefix, '--resume', 'id', 'extra']);
    rejects([...prefix, '--resume=id', 'extra']);
    rejects([...prefix, '--resume', 'id', '--resume', 'id']);
    rejects([...prefix, '--resume=id', '--resume=id']);
    for (const id of ['', ' ', ' id', 'id ', '-id']) {
      rejects([...prefix, '--resume', id]);
      rejects([...prefix, `--resume=${id}`]);
    }
  }
});
