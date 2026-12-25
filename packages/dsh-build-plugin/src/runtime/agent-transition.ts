import type { SessionData } from '@deepseek-ai/dsh-session-data';

export const AGENT_TRANSITION_PHASES = [
  'freeze-input',
  'quiesce-source',
  'flush-source',
  'fork-child',
  'dispose-source-handle',
  'create-child',
  'rebind-child',
  'commit-child',
  'restore-input',
] as const;

export type AgentTransitionPhase = (typeof AGENT_TRANSITION_PHASES)[number];

/**
 * （保活切换状态机）：switch-observe 相位序。切走不再取消源回合、
 * 不再拆源句柄——句柄与会话绑定活进「活会话表」，切换从「拆了重来」变成
 * 「只换我在看哪一个」
 *
 *   freeze → flush source（落盘合同不变）→ register source（观察
 *   面卸下、句柄+绑定整组活进活会话表）→ 观察重绑 target（表内活会话 =
 *   重绑现有句柄，**不调 `agents.resume`**；冷目标 = 既有
 *   `createOrResumeAgent`）→ commit → restore input。
 *
 * 与 的 resume-existing 序（`quiesce-source` + `dispose-source-handle`
 * 两相位、post-dispose 从 persistence resume 回 source）的机制差：那两相位
 * **退役**（切走零 cancel、零 dispose、零 `clear()`）；`submitLane.whenIdle`
 * 不再出现在相位序里属相位序删步，不是改 lane 语义。失败分层随 dispose 相位
 * 消失而重定义（合同 6「回滚与失败语义不变」——三句逐字保留，机制改写）：
 * register 完成前失败 = 什么都没换，仅恢复输入；register 之后、commit 之前
 * 失败 = rollback = **重绑活的 source 句柄** + 重放批（不再从 persistence
 * `agents.resume` 回 source）；重绑 source 自身失败 = fatal fail closed →
 * 统一 teardown。recoveryGeneration 结构与 / 相同。
 *
 * `transitionToExisting`（resume-existing 八相位机）已
 * 随 被本方法取代并删除——仓库内零生产调用、冷目标臂折在 `rebindTarget`
 * 相位内，且现行合同（session-branching-transition「忙时切换与活会话表」）
 * 只认本相位序。
 */
export const SWITCH_OBSERVE_PHASES = [
  'freeze-input',
  'flush-source',
  'register-source',
  'rebind-target',
  'commit-target',
  'restore-input',
] as const;

export type SwitchObservePhase = (typeof SWITCH_OBSERVE_PHASES)[number];

/**
 * Render a transition outcome's original error for the
 * log. The coordinator carries the host's own failure (e.g. the
 * `SessionFormatUnsupportedError` that made a `/resume` target unusable) on
 * `outcome.error`; the user-facing command_result is deliberately neutral, so
 * WITHOUT logging this the rollback reason was invisible (the tmux
 * acceptance blocker diagnosis path). Errors keep their stack; non-Errors
 * fall back to String().
 */
const CLEANUP_CAUSE = Symbol.for('dsh-build.cleanup-cause');
const MAX_ERROR_DEPTH = 4;
const MAX_ERROR_NODES = 24;
const MAX_CAUSE_ENTRIES = 8;

interface ErrorRenderState {
  seen: Set<object>;
  nodes: number;
}

function renderTransitionError(value: unknown, state: ErrorRenderState, depth: number): string {
  if (depth > MAX_ERROR_DEPTH) return '[depth limit]';
  if (value === null || value === undefined) return String(value);
  if (typeof value !== 'object') return String(value);
  if (state.seen.has(value)) return '[circular cause]';
  if (state.nodes >= MAX_ERROR_NODES) return '[cause limit]';
  state.seen.add(value);
  state.nodes += 1;
  if (value instanceof Error) {
    let head: string;
    try {
      head = value.stack ?? `${value.name}: ${value.message}`;
    } catch {
      head = `${value.name}: ${value.message}`;
    }
    const sections: string[] = [head];
    const aggregate = (value as { errors?: unknown }).errors;
    if (Array.isArray(aggregate) && aggregate.length > 0) {
      for (const inner of aggregate.slice(0, MAX_CAUSE_ENTRIES)) {
        sections.push(`[aggregate] ${renderTransitionError(inner, state, depth + 1)}`);
      }
    }
    let cause: unknown;
    try {
      cause = (value as { cause?: unknown }).cause;
    } catch {
      cause = undefined;
    }
    if (cause !== undefined) {
      sections.push(`[cause] ${renderTransitionError(cause, state, depth + 1)}`);
    }
    let cleanup: unknown;
    try {
      cleanup = (value as unknown as Record<symbol, unknown>)[CLEANUP_CAUSE];
    } catch {
      cleanup = undefined;
    }
    if (cleanup !== undefined && cleanup !== cause) {
      sections.push(`[cleanup] ${renderTransitionError(cleanup, state, depth + 1)}`);
    }
    return sections.length === 1 ? head : sections.join('\n');
  }
  if (Array.isArray(value)) {
    return value.slice(0, MAX_CAUSE_ENTRIES)
      .map((inner) => renderTransitionError(inner, state, depth + 1))
      .join(', ');
  }
  let keys: string[] = [];
  try {
    keys = Object.keys(value).slice(0, MAX_CAUSE_ENTRIES);
  } catch {
    return '[unrenderable cause]';
  }
  return `{${keys
    .map((key) => {
      let inner: unknown;
      try {
        inner = (value as Record<string, unknown>)[key];
      } catch {
        inner = '[unreadable]';
      }
      return `${key}: ${renderTransitionError(inner, state, depth + 1)}`;
    })
    .join(', ')}}`;
}

/**
 * Render a transition failure for the operator log. A normal no-cause Error
 * keeps its exact stack (stable formatting); bounded, cycle-safe cause /
 * AggregateError.errors / cleanup-cause sections are appended only when
 * present.
 */
export function describeTransitionError(error: unknown): string {
  return renderTransitionError(error, { seen: new Set<object>(), nodes: 0 }, 0);
}

export interface DeliveryIdentity {
  readonly sessionId: string;
  readonly agentRef: object;
}

export interface DeliveryToken {
  readonly generation: number;
  readonly identity: DeliveryIdentity;
}

/** A durable child whose write handle has not yet been handed to the host. */
export interface PendingFork<Handle> extends Pick<SessionData, 'close'> {
  readonly id: string;
  create(): Promise<Handle>;
}

export interface AgentTransitionDependencies<Handle, Binding> {
  freezeInput(): void | Promise<void>;
  quiesceSource(): void | Promise<void>;
  flushSource(): void | Promise<void>;
  forkChild(): Promise<PendingFork<Handle>>;
  assertCurrent(sourceDisposed: boolean): void;
  disposeSourceHandle(): void | Promise<void>;
  rebindChild(child: Handle, generation: number): Binding | Promise<Binding>;
  commitChild(binding: Binding, generation: number): void | Promise<void>;
  cleanupChild(child: Handle): void | Promise<void>;
  resumeParent(generation: number): Handle | Promise<Handle>;
  rebindParent(parent: Handle, generation: number): Binding | Promise<Binding>;
  commitParent(binding: Binding, generation: number): void | Promise<void>;
  restoreInput(): void | Promise<void>;
  failClosed(error: unknown): void | Promise<void>;
  onPhase?(phase: AgentTransitionPhase, generation: number): void;
}

export type AgentTransitionOutcome =
  | { readonly status: 'committed'; readonly generation: number }
  | { readonly status: 'rolled-back'; readonly generation: number; readonly error: unknown }
  | { readonly status: 'fatal'; readonly generation: number; readonly error: unknown; readonly recoveryError: unknown };

/**
 * switch-observe 的接缝。与 resume-existing 序的差异即合
 * 同差——无 `quiesceSource`/`disposeSourceHandle`/`resumeSource`：切走零
 * cancel 零拆句柄；rollback（`rebindSource`）重绑的是**仍活着的** source
 * 句柄，不走 persistence。`registerSource` 把 source 卸下观察面并登记进活
 * 会话表（之后 source 恒活，任何失败都不再处于「句柄所有权不确定」态——
 * 旧序的 dispose 窗口 fatal 分层随之消失）。
 */
export interface SwitchObserveDependencies<Target, Binding> {
  freezeInput(): void | Promise<void>;
  flushSource(): void | Promise<void>;
  registerSource(): void | Promise<void>;
  rebindTarget(generation: number): Target | Promise<Target>;
  commitTarget(binding: Target, generation: number): void | Promise<void>;
  /** Best-effort undo of a partially bound target. Live-table targets are
   * intact by construction (nothing was disposed) and clean up to a no-op;
   * cold targets dispose their half-built surfaces + fresh handle. */
  cleanupTarget(target: Target): void | Promise<void>;
  /** Rebind the LIVING source (still in the live table — never disposed). The
   * implementation resolves the source entry itself; there is nothing to
   * re-resume from persistence. */
  rebindSource(generation: number): Binding | Promise<Binding>;
  commitSource(binding: Binding, generation: number): void | Promise<void>;
  restoreInput(): void | Promise<void>;
  failClosed(error: unknown): void | Promise<void>;
  onPhase?(phase: SwitchObservePhase, generation: number): void;
}

export class TransitionInProgressError extends Error {
  constructor() {
    super('an agent transition is already in progress');
    this.name = 'TransitionInProgressError';
  }
}

/**
 * Coordinates the public DSH single-active-agent transition sequence.
 * Generation changes invalidate old async delivery before any durable handle is
 * replaced; post-dispose recovery receives a second fresh generation.
 */
export class AgentTransitionCoordinator<Handle, Binding> {
  private generationValue = 0;
  private running = false;
  private idleResolvers: Array<() => void> = [];

  get generation(): number {
    return this.generationValue;
  }

  get inProgress(): boolean {
    return this.running;
  }

  /** Resolve once the current transition settles; immediate when idle. */
  whenIdle(): Promise<void> {
    if (!this.running) return Promise.resolve();
    return new Promise<void>((resolve) => { this.idleResolvers.push(resolve); });
  }

  private markIdle(): void {
    this.running = false;
    for (const resolve of this.idleResolvers.splice(0)) resolve();
  }

  capture(identity: DeliveryIdentity): DeliveryToken {
    return { generation: this.generationValue, identity };
  }

  accepts(token: DeliveryToken, current: DeliveryIdentity | null): boolean {
    return token.generation === this.generationValue
      && current !== null
      && token.identity.sessionId === current.sessionId
      && token.identity.agentRef === current.agentRef;
  }

  async transition(deps: AgentTransitionDependencies<Handle, Binding>): Promise<AgentTransitionOutcome> {
    if (this.running) throw new TransitionInProgressError();
    this.running = true;
    const generation = ++this.generationValue;
    let fork: PendingFork<Handle> | undefined;
    let child: Handle | undefined;
    let sourceDisposed = false;
    let sourceDisposeStarted = false;

    const phase = async <T>(name: AgentTransitionPhase, operation: () => T | Promise<T>): Promise<T> => {
      deps.onPhase?.(name, this.generationValue);
      return await operation();
    };
    try {
      await phase('freeze-input', () => deps.freezeInput());
      await phase('quiesce-source', () => deps.quiesceSource());
      await phase('flush-source', () => deps.flushSource());
      fork = await phase('fork-child', () => deps.forkChild());
      await phase('dispose-source-handle', () => {
        deps.assertCurrent(false);
        sourceDisposeStarted = true;
        return deps.disposeSourceHandle();
      });
      sourceDisposed = true;
      child = await phase('create-child', () => {
        // Ownership transfers at the call, even when agent creation rejects.
        deps.assertCurrent(true);
        const pending = fork!;
        fork = undefined;
        return pending.create();
      });
      const binding = await phase('rebind-child', () => deps.rebindChild(child!, generation));
      await phase('commit-child', () => deps.commitChild(binding, generation));
      await phase('restore-input', () => deps.restoreInput());
      return { status: 'committed', generation };
    } catch (error) {
      try {
        if (fork !== undefined) await fork.close();
        else if (child !== undefined) await deps.cleanupChild(child);
      } catch (cleanupError) {
        error = new AggregateError([error, cleanupError], 'Branch transition and cleanup failed');
      }
      if (sourceDisposeStarted && !sourceDisposed) {
        // Binding teardown may already have happened, and handle ownership is
        // uncertain. Never restore input or publish a replacement agent.
        await deps.failClosed(error);
        return { status: 'fatal', generation, error, recoveryError: error };
      }
      if (!sourceDisposed) {
        await deps.restoreInput();
        return { status: 'rolled-back', generation, error };
      }

      const recoveryGeneration = ++this.generationValue;
      try {
        const parent = await deps.resumeParent(recoveryGeneration);
        const binding = await deps.rebindParent(parent, recoveryGeneration);
        await deps.commitParent(binding, recoveryGeneration);
        await deps.restoreInput();
        return { status: 'rolled-back', generation: recoveryGeneration, error };
      } catch (recoveryError) {
        await deps.failClosed(recoveryError);
        return { status: 'fatal', generation: recoveryGeneration, error, recoveryError };
      }
    } finally {
      this.markIdle();
    }
  }

  /**
   * 保活切换：switch-observe 相位序（SWITCH_OBSERVE_PHASES）。
   * 与 `transition`（fork/rewind）共用同一条 generation/rollback 机制；失败
   * 分层随 dispose 相位消失而重定义（合同 6 三句逐字保留、机制改写）：
   *
   * - `registerSource` 完成前失败：什么都没换（source 仍是当前窗口）——仅
   *   恢复输入，rolled-back（旧序 pre-dispose 分层的对应物）；
   * - register 之后、commit 之前失败：rollback = `rebindSource` 重绑**活的**
   *   source 句柄 + 重放批，新 recoveryGeneration（旧序 post-dispose 分层的
   *   对应物；不再有 persistence resume）；
   * - 重绑 source 自身失败：fatal → `failClosed` → 统一 teardown。
   */
  async transitionObserve<SwitchTarget, SwitchBinding>(
    deps: SwitchObserveDependencies<SwitchTarget, SwitchBinding>,
  ): Promise<AgentTransitionOutcome> {
    if (this.running) throw new TransitionInProgressError();
    this.running = true;
    const generation = ++this.generationValue;
    let target: SwitchTarget | undefined;
    let targetCleaned = false;
    let sourceRegistered = false;

    const phase = async <T>(name: SwitchObservePhase, operation: () => T | Promise<T>): Promise<T> => {
      deps.onPhase?.(name, this.generationValue);
      return await operation();
    };
    const cleanupTarget = async (): Promise<void> => {
      if (target === undefined || targetCleaned) return;
      targetCleaned = true;
      await deps.cleanupTarget(target);
    };

    try {
      await phase('freeze-input', () => deps.freezeInput());
      await phase('flush-source', () => deps.flushSource());
      await phase('register-source', () => deps.registerSource());
      sourceRegistered = true;
      target = await phase('rebind-target', () => deps.rebindTarget(generation));
      await phase('commit-target', () => deps.commitTarget(target!, generation));
      await phase('restore-input', () => deps.restoreInput());
      return { status: 'committed', generation };
    } catch (error) {
      try {
        await cleanupTarget();
      } catch {
        // Preserve the transition failure. Cleanup is best-effort and idempotent.
      }
      if (!sourceRegistered) {
        // Nothing changed hands yet: the source is still the current window.
        await deps.restoreInput();
        return { status: 'rolled-back', generation, error };
      }

      // Post-register rollback: rebind the LIVING source handle under a fresh
      // generation (keep-alive semantics — the source was never disposed, so
      // there is nothing to re-resume from persistence).
      const recoveryGeneration = ++this.generationValue;
      try {
        const binding = await deps.rebindSource(recoveryGeneration);
        await deps.commitSource(binding, recoveryGeneration);
        await deps.restoreInput();
        return { status: 'rolled-back', generation: recoveryGeneration, error };
      } catch (recoveryError) {
        await deps.failClosed(recoveryError);
        return { status: 'fatal', generation: recoveryGeneration, error, recoveryError };
      }
    } finally {
      this.markIdle();
    }
  }
}
