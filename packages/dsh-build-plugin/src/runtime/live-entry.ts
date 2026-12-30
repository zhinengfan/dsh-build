//! 活会话条目的显式生命周期：每条的观察面/存活面释放、登记与摘除。
//!
//! `LiveSessionEntry` 已是每个保活会话的唯一资源载体；本模块只回答「哪些面
//! 按哪种 clear 语义释放、何时摘除登记」。不新增所有权记账、通用 disposer
//! 注册表或包装层 —— 条目字段上的显式 disposer 仍是唯一机制。

import { randomUUID } from 'node:crypto';
import { SubmissionLedger } from './submission-receipt.js';
import { SubmitLane } from './submit-lane.js';
import { SubmissionQueueProjection } from './submission-queue.js';
import { cancelChangePreviews } from './turn-changes.js';
import { cancelCommandAdmissions } from './command-attachments.js';
import type { AgentHandle } from '@deepseek-ai/dsh-agent';
import {
  currentLiveEntryOf,
  clearSessionWatermark,
  liveTableOf,
  type LiveSessionEntry,
  type RuntimeState,
} from './state.js';

/** Named, exception-isolated cleanup step for the existing disposal lists. */
function disposeOwned(
  failures: string[],
  name: string,
  dispose: (() => unknown) | null | undefined,
): void {
  if (dispose === null || dispose === undefined) return;
  try {
    dispose();
  } catch (error) {
    failures.push(`${name}: ${error instanceof Error ? error.message : String(error)}`);
  }
}

/**
 * 观察面拆除（切走 / 失败目标只卸这些）：queue watch、
 * visibility/adapters/catalog watch、work surfaces、@file query、命令注册。
 * 存活面（listener/stream/审批/提问/命令桥/快照/batcher/projector/config/
 * 模型 ref）原样留在条目上。每个槽先取出再调用，单个 disposer 抛错不阻断
 * 其余面（失败按名字返回，不发散成框架）。
 */
function disposeObservationSurfaces(entry: LiveSessionEntry): string[] {
  const failures: string[] = [];
  disposeOwned(failures, 'cancelCommandAdmissions', () => cancelCommandAdmissions(entry));
  disposeOwned(failures, 'cancelChangePreviews', () => cancelChangePreviews(entry.session));
  const queueWatch = entry.disposeQueueWatch;
  entry.disposeQueueWatch = null;
  disposeOwned(failures, 'disposeQueueWatch', queueWatch);
  const visibilityWatch = entry.disposeVisibilityWatch;
  entry.disposeVisibilityWatch = null;
  disposeOwned(failures, 'disposeVisibilityWatch', visibilityWatch);
  const adaptersWatch = entry.disposeAdaptersWatch;
  entry.disposeAdaptersWatch = null;
  disposeOwned(failures, 'disposeAdaptersWatch', adaptersWatch);
  const permissionCatalogWatch = entry.disposePermissionCatalogWatch;
  entry.disposePermissionCatalogWatch = null;
  disposeOwned(failures, 'disposePermissionCatalogWatch', permissionCatalogWatch);
  const workSurfaces = entry.workSurfaces;
  entry.workSurfaces = null;
  disposeOwned(failures, 'workSurfaces.dispose', workSurfaces == null ? null : () => workSurfaces.dispose());
  const fileReferenceQuery = entry.fileReferenceQuery;
  entry.fileReferenceQuery = null;
  disposeOwned(failures, 'fileReferenceQuery.abort', fileReferenceQuery == null
    ? null
    : () => fileReferenceQuery.controller.abort());
  const disposeCommands = entry.disposeCommands;
  entry.disposeCommands = null;
  disposeOwned(failures, 'disposeCommands', disposeCommands);
  return failures;
}

/**
 * 条目死亡的全量拆除。`clear` 区分既有合同：fork/rewind 与退出（true）结清
 * 挂起审批/提问；切换失败目标（false）零 clear/零 resolve。观察面与存活面
 * 是同一份实现的两段，不再维护四份近似列表。
 */
export function disposeEntrySurfaces(entry: LiveSessionEntry, opts: { clear: boolean }): string[] {
  const failures: string[] = [];
  const listener = entry.disposeListener;
  entry.disposeListener = null;
  disposeOwned(failures, 'disposeListener', listener);
  const runWatch = entry.disposeMemberRuns;
  entry.disposeMemberRuns = undefined;
  disposeOwned(failures, 'disposeMemberRuns', runWatch ?? null);
  const streamWatch = entry.disposeStreamWatch;
  entry.disposeStreamWatch = null;
  disposeOwned(failures, 'disposeStreamWatch', streamWatch);
  const disposeApproval = entry.disposeApproval;
  entry.disposeApproval = null;
  disposeOwned(failures, 'disposeApproval', disposeApproval);
  const approvalAnswerer = entry.approvalAnswerer;
  entry.approvalAnswerer = null;
  if (opts.clear) {
    disposeOwned(failures, 'approvalAnswerer.clear', approvalAnswerer == null ? null : () => approvalAnswerer.clear());
  }
  const disposeQuestions = entry.disposeQuestions;
  entry.disposeQuestions = null;
  disposeOwned(failures, 'disposeQuestions', disposeQuestions);
  const questionBridge = entry.questionBridge;
  entry.questionBridge = null;
  if (opts.clear) {
    disposeOwned(failures, 'questionBridge.clear', questionBridge == null ? null : () => questionBridge.clear());
  }
  const snapshotTimer = entry.disposeSnapshotTimer;
  entry.disposeSnapshotTimer = null;
  disposeOwned(failures, 'disposeSnapshotTimer', snapshotTimer);
  const snapshotBuilder = entry.snapshotBuilder;
  entry.snapshotBuilder = null;
  disposeOwned(failures, 'snapshotBuilder.dispose', snapshotBuilder == null ? null : () => snapshotBuilder.dispose());
  const batcher = entry.batcher;
  entry.batcher = null;
  disposeOwned(failures, 'batcher.close', batcher == null ? null : () => batcher.close());
  entry.recomputeConfigs = null;
  entry.commandBridge = null;
  entry.toolPresenter = null;
  entry.configStore = null;
  entry.projector = null;
  failures.push(...disposeObservationSurfaces(entry));
  return failures;
}

/** 摘除一个已完成拆除的条目登记；当前窗口选择器同步悬空。 */
export function dropLiveEntry(state: RuntimeState, entry: LiveSessionEntry): void {
  if (liveTableOf(state).get(entry.sessionId) !== entry) return;
  const failures: string[] = [];
  liveTableOf(state).delete(entry.sessionId);
  if (state.activeSessionId === entry.sessionId) {
    state.activeSessionId = null;
    disposeOwned(failures, 'mcpDiagnostics.close', () => state.mcpDiagnostics?.close());
    disposeOwned(failures, 'resumeFrameRead.abort', () => state.resumeFrameRead?.abort());
    disposeOwned(failures, 'resumeSearch.abort', () => state.resumeSearch?.controller.abort());
  }
  disposeOwned(failures, 'userTerminal.hideFor', () => state.userTerminal?.hideFor(entry.handle.agent));
  if (failures.length) throw new AggregateError(failures, 'Session view cleanup failed');
}

/** Fork/rewind 老路径：句柄死亡的全量拆除（带 clear）。 */
export function disposeChatBindings(state: RuntimeState): string[] {
  const entry = currentLiveEntryOf(state);
  if (entry === null) return [];
  return disposeLiveEntry(state, entry, { clear: true });
}

/** 保活切换的失败目标清理：同量拆、零 clear/零 resolve（6 中间态防线；
 * mutation 3 钉在此处）。 */
export function disposeChatWindowForSwitch(state: RuntimeState): string[] {
  const entry = currentLiveEntryOf(state);
  if (entry === null) return [];
  return disposeLiveEntry(state, entry, { clear: false });
}

export function disposeLiveEntry(state: RuntimeState, entry: LiveSessionEntry, opts: { clear: boolean }): string[] {
  const failures = disposeEntrySurfaces(entry, opts);
  try {
    dropLiveEntry(state, entry);
  } catch (error) {
    if (error instanceof AggregateError) failures.push(...error.errors.map(String));
    else failures.push('dropLiveEntry: ' + String(error));
  }
  return failures;
}

/** 窗口判定：该条目当前是否是被投影到屏幕的会话窗口（batcher sink 的投递
 * 门、后台路径的镜像锁步门都以此为准 —— 表驱动，无第二状态源）。 */
export function isWindowEntry(state: RuntimeState, entry: LiveSessionEntry): boolean {
  return currentLiveEntryOf(state) === entry;
}

/** 取得（或登记）该句柄的活会话表条目。同 id 旧条目句柄不一致 = 外部已把
 * 该会话 resume 成了新句柄（宿主同 id 冲突会抛错，此态只可能来自旧条目句
 * 柄已死）—— best-effort 拆旧表面后让位新句柄。 */
export function ensureLiveEntry(
  state: RuntimeState,
  handle: AgentHandle,
): LiveSessionEntry {
  const agent = handle.agent;
  const sessionId = String(agent.session.id);
  const table = liveTableOf(state);
  const existing = table.get(sessionId);
  if (existing !== undefined && existing.handle === handle) return existing;
  if (existing !== undefined) {
    const failures = disposeEntrySurfaces(existing, { clear: true });
    dropLiveEntry(state, existing);
    if (failures.length > 0) {
      throw new Error(`live entry replacement cleanup failed: ${failures.join('; ')}`);
    }
  }
  // A failed disposal may retain its watermark until another handle binds.
  clearSessionWatermark(state, sessionId);
  const entry: LiveSessionEntry = {
    sessionId,
    instance: randomUUID(),
    submissions: new SubmissionLedger(),
    submitLane: new SubmitLane(),
    queueProjection: new SubmissionQueueProjection(),
    session: agent.session,
    handle,
    modelSelectionIntent: 0,
    durableTurnLoadWatermark: agent.session.seq,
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
  return entry;
}

/**
 * 卸下条目的观察面（切走 = unbind；一切向当前屏幕投递的面
 * 在这里断开），存活面（listener/stream watch/桥/快照定时器/batcher/折卷
 * projector）原样留驻。条目是当前窗口时同时清掉平面镜像（窗口悬空直到下
 * 一次 bind）。切走零 `clear`、零 resolve（6 中间态防线； 全量
 * 归属合同钉在）。
 *
 * 切换修复：命令注册随 unbind 拆除（重绑时 `enterChat` 重装）。命令
 * 注册是窗口观察面而非存活面 —— 宿主 commands registry 是进程级单例，同名
 * 命令只允许一份 live 注册；切走不拆会让下一个冷目标 `enterChat` 的
 * install 撞上 dsh-commands 重复注册（canonical smoke 实证：
 * `command "exit" is already registered` → 每次切换整场回滚）。桥对象与
 * 其余存活面照旧随条目留驻。
 */
export function unbindChatWindow(state: RuntimeState, entry: LiveSessionEntry): string[] {
  // one throwing host disposer must not skip the remaining
  // observation faces, clear survival state, or mask the transition error that
  // triggered this cleanup. `disposeObservationSurfaces` takes each slot before
  // invoking it, so a throwing disposer is never retried by a later unbind.
  state.userTerminal?.hideFor(entry.handle.agent);
  const failures = disposeObservationSurfaces(entry);
  // 窗口悬空：选择器只指向条目，不持有资源；存活面仍在条目里，等待下一次
  // bind 或 teardown。
  if (isWindowEntry(state, entry)) {
    state.resumeFrameRead?.abort();
    state.resumeSearch?.controller.abort();
    state.activeSessionId = null;
  }
  return failures;
}
