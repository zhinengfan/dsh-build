import { execFileSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { runDiffCommand, diffPickerAction } from '../lib/runtime/diff-catalog.js';
import { readDoctorReport } from '../lib/runtime/doctor.js';
import { installTurnChanges, turnChanges } from '../lib/runtime/turn-changes.js';

const cwd = realpathSync(mkdtempSync(join(tmpdir(), 'ux-contract-')));
try {
  const git = (...args) => execFileSync('git', args, { cwd });
  git('init', '-q');
  const path = 'raw/a.rs';
  const file = join(cwd, path);
  const session = { id: 'contract' };
  const listeners = new Map();
  const services = {
    workspaceChanges: { summary: () => ({
      cwd, turn: 1, total: 1, added: 1, deleted: 1, snapshot: true,
      files: [{ path, display: 'Label', added: 1, deleted: 1 }],
    }) },
  };
  const ctx = { get: key => services[key], on: (key, fn) => listeners.set(key, fn) };
  installTurnChanges(ctx);
  const marker = { type: 'workspace/changes', seq: 2, data: { turn: 1 } };
  listeners.get('session/event')(session, marker);
  const changes = turnChanges(session, [marker], 1, []);
  const doctor = await readDoctorReport({
    ctx, agent: { session }, locale: 'en', orca: { env: { TERM_PROGRAM: 'Orca' }, home: cwd },
  });
  mkdirSync(join(cwd, 'raw'));
  writeFileSync(file, 'old\n');
  git('add', path);
  writeFileSync(file, 'new\n');
  const events = {};
  const push = event => { events[event.kind] = event.payload; };
  await runDiffCommand(session, cwd, '', push);
  await diffPickerAction(session, cwd, {
    type: 'diff-picker', scope: 'preview', text: path, requestId: 'contract', values: { staged: false },
  }, push);
  console.log(JSON.stringify({ doctor, changes, ...events }));
} finally {
  rmSync(cwd, { recursive: true, force: true });
}
