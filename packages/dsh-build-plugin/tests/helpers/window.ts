/**
 * Test-only window fixture helpers.
 *
 * Production owns per-session resources on `LiveSessionEntry`; tests should not
 * recreate the removed flat mirrors. These helpers build/inspect the real live
 * entry through the same exported table + read-view seam, so a fixture exercises
 * the production ownership path rather than a parallel state shape.
 */
import { randomUUID } from 'node:crypto';
import { SubmissionLedger } from '../../src/runtime/submission-receipt.js';
import { SubmitLane } from '../../src/runtime/submit-lane.js';
import { SubmissionQueueProjection } from '../../src/runtime/submission-queue.js';
import type { AgentHandle, ModelSelection } from '@deepseek-ai/dsh-agent';
import { ReasoningEffortId } from '@deepseek-ai/dsh-llm';
import type { Session } from '@deepseek-ai/dsh-session';
import {
  activeHandleOf,
  activeModelSelectionOf,
  activeSessionOf,
  currentLiveEntryOf,
  installWindowReadViews,
  liveTableOf,
  type LiveSessionEntry,
  type RuntimeState,
} from '../../src/runtime/state.js';
export { activeHandleOf, activeModelSelectionOf, activeSessionOf };
type FixtureSelection = Omit<ModelSelection, 'reasoningEffort'> & { reasoningEffort?: string };

export interface ModelFixture {
  current: FixtureSelection | undefined;
  /** Accepted from older fixture objects. */
  assembled?: FixtureSelection;
}

export function testAgentModel(fixture: ModelFixture = { current: undefined }): AgentHandle['agent']['model'] {
  return {
    current() {
      const selected = fixture.current;
      if (selected === undefined) return undefined;
      const { provider, model, reasoningEffort } = selected;
      return { provider, model, ...(reasoningEffort === undefined ? {} : { reasoningEffort: ReasoningEffortId(reasoningEffort) }) };
    },
    select(selection) { fixture.current = { ...selection }; },
  };
}

export function withTestAgentModel(handle: AgentHandle, fixture?: ModelFixture): AgentHandle {
  if (fixture !== undefined || handle.agent.model === undefined) {
    Object.assign(handle.agent, { model: testAgentModel(fixture) });
  }
  return handle;
}

export interface TestWindowFields {
  session?: unknown;
  handle?: unknown;
  sessionId?: string;
  modelSelection?: ModelFixture;
  /** Legacy fixture key; mapped to `modelSelection`. */
  modelSelectionRef?: ModelFixture;
  configStore?: unknown;
  commandBridge?: unknown;
  approvalAnswerer?: unknown;
  questionBridge?: unknown;
  toolPresenter?: unknown;
  snapshotBuilder?: unknown;
  workSurfaces?: unknown;
  batcher?: unknown;
  recomputeConfigs?: unknown;
  disposeListener?: unknown;
  disposeStreamWatch?: unknown;
  disposeVisibilityWatch?: unknown;
  disposeAdaptersWatch?: unknown;
  disposePermissionCatalogWatch?: unknown;
  disposeSnapshotTimer?: unknown;
  disposeCommands?: unknown;
  disposeQueueWatch?: unknown;
  disposeApproval?: unknown;
  disposeQuestions?: unknown;
  fileReferenceQuery?: unknown;
}

function stubSession(sessionId: string): Session {
  return {
    id: sessionId,
    header: { id: sessionId },
    seq: 0,
    snapshotEvents: () => [],
  } as unknown as Session;
}

function ensureSessionShape(session: Session, sessionId: string): Session {
  const record = session as unknown as { header?: { id?: string; cwd?: string } };
  if (record.header === undefined) record.header = { id: sessionId };
  return session;
}

/**
 * Create or update the current window entry from test fields, then point the
 * read-only window view at it. Unknown/omitted fields keep their previous value.
 */
export function bindTestWindow(state: RuntimeState, fields: TestWindowFields = {}): LiveSessionEntry | null {
  // Explicit null is a real fixture intent: clear the active window instead of
  // silently keeping the previous entry. Omitted fields keep their values.
  const hasExplicitNull = (Object.hasOwn(fields, 'session') && fields.session === null)
    || (Object.hasOwn(fields, 'handle') && fields.handle === null);
  if (hasExplicitNull) {
    clearTestWindow(state);
    return null;
  }
  const legacyHandle = fields.handle as AgentHandle | undefined;
  const handleSession = (legacyHandle?.agent as { session?: Session } | undefined)?.session;
  const session = (fields.session as Session | undefined) ?? handleSession;
  const sessionId = fields.sessionId
    ?? String(session?.id ?? currentLiveEntryOf(state)?.sessionId ?? 'session-test');
  const table = liveTableOf(state);
  let entry = table.get(sessionId);
  if (entry === undefined) {
    const effectiveSession = ensureSessionShape(session ?? stubSession(sessionId), sessionId);
    const effectiveHandle = legacyHandle ?? ({ async dispose() {}, agent: { session: effectiveSession, cancel() {}, whenIdle: async () => {} } } as unknown as AgentHandle);
    entry = {
      sessionId,
      instance: randomUUID(),
      submissions: new SubmissionLedger(),
      submitLane: new SubmitLane(),
      queueProjection: new SubmissionQueueProjection(),
      session: effectiveSession,
      handle: effectiveHandle,
      modelSelectionIntent: 0,
      durableTurnLoadWatermark: 0,
      projector: null,
      rebindActive: false,
      batcher: null,
      disposeListener: null,
      disposeStreamWatch: null,
      toolPresenter: null,
      approvalAnswerer: null,
      disposeApproval: null,
      questionBridge: null,
      disposeQuestions: null,
      commandBridge: null,
      disposeCommands: null,
      snapshotBuilder: null,
      disposeSnapshotTimer: null,
      configStore: null,
      recomputeConfigs: null,
      disposeQueueWatch: null,
      disposeVisibilityWatch: null,
      disposeAdaptersWatch: null,
      disposePermissionCatalogWatch: null,
      workSurfaces: null,
      fileReferenceQuery: null,
    };
    table.set(sessionId, entry);
  }
  if (fields.session != null) entry.session = ensureSessionShape(fields.session as Session, sessionId);
  if (fields.handle != null) {
    const replacement = fields.handle as AgentHandle;
    // Replacing the fixture's followup/cancel stubs within the same entry
    // keeps that session's model unless the new fixture supplies its own.
    if (replacement.agent.model === undefined && entry.handle.agent.model !== undefined) {
      Object.assign(replacement.agent, { model: entry.handle.agent.model });
    }
    entry.handle = replacement;
  }
  const modelSelection = fields.modelSelection ?? fields.modelSelectionRef;
  withTestAgentModel(entry.handle, modelSelection);
  for (const key of [
    'configStore', 'commandBridge', 'approvalAnswerer', 'questionBridge', 'toolPresenter',
    'snapshotBuilder', 'workSurfaces', 'batcher', 'recomputeConfigs', 'disposeListener',
    'disposeStreamWatch', 'disposeVisibilityWatch', 'disposeAdaptersWatch',
    'disposePermissionCatalogWatch', 'disposeSnapshotTimer', 'disposeCommands',
    'disposeQueueWatch', 'disposeApproval', 'disposeQuestions', 'fileReferenceQuery',
  ] as const) {
    if (fields[key] !== undefined) (entry as unknown as Record<string, unknown>)[key] = fields[key];
  }
  state.activeSessionId = sessionId;
  if (state.deliveredWindow?.sessionId === sessionId && state.deliveredWindow.instance === undefined) {
    state.deliveredWindow = { ...state.deliveredWindow, instance: entry.instance };
  }
  installWindowReadViews(state);
  return entry;
}

/** Clear the active window selector and its table entry (empty-window fixture). */
export function clearTestWindow(state: RuntimeState): void {
  const entry = currentLiveEntryOf(state);
  if (entry !== null) liveTableOf(state).delete(entry.sessionId);
  state.activeSessionId = null;
  installWindowReadViews(state);
}

/** The current window entry (same lookup production uses). */
export function windowOf(state: RuntimeState): LiveSessionEntry | null {
  return currentLiveEntryOf(state);
}

/**
 * Build a window from the historical flat properties that a legacy fixture
 * object literal still carries, then remove those data properties so the state
 * has one owner (the live entry) plus read-only getters.
 */
export function adoptLegacyWindow(state: RuntimeState): LiveSessionEntry | null {
  const legacy = state as unknown as Record<string, unknown>;
  const hasWindow = legacy.session != null || legacy.handle != null;
  if (!hasWindow) {
    const extras: TestWindowFields = {
      configStore: legacy.configStore,
      commandBridge: legacy.commandBridge,
      approvalAnswerer: legacy.approvalAnswerer,
      questionBridge: legacy.questionBridge,
      snapshotBuilder: legacy.snapshotBuilder,
      workSurfaces: legacy.workSurfaces,
      batcher: legacy.batcher,
      recomputeConfigs: legacy.recomputeConfigs,
      disposeVisibilityWatch: legacy.disposeVisibilityWatch,
      disposeListener: legacy.disposeListener,
    };
    const hasExtra = Object.values(extras).some((value) => value != null);
    for (const key of [
      'session', 'handle', 'modelSelectionRef', 'configStore', 'commandBridge',
      'approvalAnswerer', 'questionBridge', 'snapshotBuilder', 'workSurfaces',
      'batcher', 'recomputeConfigs', 'disposeListener', 'disposeVisibilityWatch',
    ]) delete legacy[key];
    if (hasExtra) return bindTestWindow(state, extras);
    installWindowReadViews(state);
    return null;
  }
  const entry = bindTestWindow(state, {
    ...(legacy.session == null ? {} : { session: legacy.session }),
    ...(legacy.handle == null ? {} : { handle: legacy.handle }),
    modelSelection: legacy.modelSelectionRef as ModelFixture | undefined,
    configStore: legacy.configStore,
    commandBridge: legacy.commandBridge,
    approvalAnswerer: legacy.approvalAnswerer,
    questionBridge: legacy.questionBridge,
    toolPresenter: legacy.toolPresenter,
    snapshotBuilder: legacy.snapshotBuilder,
    workSurfaces: legacy.workSurfaces,
    batcher: legacy.batcher,
    recomputeConfigs: legacy.recomputeConfigs,
    disposeListener: legacy.disposeListener,
    disposeStreamWatch: legacy.disposeStreamWatch,
    disposeVisibilityWatch: legacy.disposeVisibilityWatch,
    disposeAdaptersWatch: legacy.disposeAdaptersWatch,
    disposePermissionCatalogWatch: legacy.disposePermissionCatalogWatch,
    disposeSnapshotTimer: legacy.disposeSnapshotTimer,
    disposeCommands: legacy.disposeCommands,
    disposeQueueWatch: legacy.disposeQueueWatch,
    disposeApproval: legacy.disposeApproval,
    disposeQuestions: legacy.disposeQuestions,
    fileReferenceQuery: legacy.fileReferenceQuery,
  });
  for (const key of [
    'session', 'handle', 'modelSelectionRef', 'configStore', 'commandBridge',
    'approvalAnswerer', 'questionBridge', 'toolPresenter', 'snapshotBuilder',
    'workSurfaces', 'batcher', 'recomputeConfigs', 'disposeListener',
    'disposeStreamWatch', 'disposeVisibilityWatch', 'disposeAdaptersWatch',
    'disposePermissionCatalogWatch', 'disposeSnapshotTimer', 'disposeCommands',
    'disposeQueueWatch', 'disposeApproval', 'disposeQuestions', 'fileReferenceQuery',
  ]) {
    delete legacy[key];
  }
  installWindowReadViews(state);
  return entry;
}
