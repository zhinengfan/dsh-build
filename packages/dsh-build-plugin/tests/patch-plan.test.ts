import assert from 'node:assert/strict';
import { test } from 'node:test';
import { ToolPresenter } from '../src/tools.js';

test('patch approval keeps move, delete and source order separate from applied effects', () => {
  const presenter = new ToolPresenter(undefined, undefined);
  const input = [
    '*** Begin Patch', '*** Delete File: old', '*** Update File: a', '*** Move to: b',
    '@@', ' context', '-one', '+two', '*** Add File: new', '+text', '+', '*** End Patch',
  ].join('\n');
  const view = presenter.presentCall('apply_patch', 'c', JSON.stringify({ input }));
  assert.deepEqual(view && typeof view === 'object' && !Array.isArray(view) && view.patchPlan, [
    { kind: 'delete', path: 'old' },
    { kind: 'move', path: 'a', destination: 'b', added: 1, removed: 1 },
    { kind: 'add', path: 'new', added: 2, removed: 0 },
  ]);
});
