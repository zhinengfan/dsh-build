import assert from 'node:assert/strict';
import type { Context } from '@deepseek-ai/cordis';
import { buildModelPickerFlatEvent } from '../../src/runtime/model-panel.js';
import type { RuntimeState } from '../../src/runtime/state.js';

/** Bind a simulated Enter to a real open picker, including its read version. */
export async function modelRequest(ctx: Context, state: RuntimeState) {
  const event = await buildModelPickerFlatEvent(ctx, state);
  assert.ok(event && event.kind === 'model_picker');
  const { snapshotId, revision } = event.payload as { snapshotId: number; revision: number };
  assert.ok(Number.isSafeInteger(snapshotId) && snapshotId > 0);
  assert.equal(revision, state.modelCatalogRevision);
  return { snapshotId, revision, requestId: `pick-${snapshotId}` };
}
