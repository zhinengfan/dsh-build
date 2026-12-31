/** Session switches and branches retain the source handle. Only the
 * observation changes, after the source flush and target preparation. */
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

export type AgentTransitionOutcome =
  | { readonly status: 'committed'; readonly generation: number }
  | { readonly status: 'rolled-back'; readonly generation: number; readonly error: unknown }
  | { readonly status: 'fatal'; readonly generation: number; readonly error: unknown; readonly recoveryError: unknown };

/** Native accepts the window address before it accepts a large history. */
export interface WindowDelivery {
  stage: 'unbound' | 'bound' | 'sealed' | 'published';
}

export interface SwitchObserveDependencies<Target, Binding> {
  freezeInput(): void | Promise<void>;
  flushSource(): void | Promise<void>;
  registerSource(): void | Promise<void>;
  rebindTarget(generation: number, delivery: WindowDelivery): Target | Promise<Target>;
  commitTarget(binding: Target, generation: number): void | Promise<void>;
  /** Best-effort undo of a partially bound target. Live-table targets are
   * intact by construction (nothing was disposed) and clean up to a no-op;
   * cold targets dispose their half-built surfaces + fresh handle. */
  cleanupTarget(target: Target): void | Promise<void>;
  /** Rebind the LIVING source (still in the live table — never disposed). The
   * implementation resolves the source entry itself; there is nothing to
   * re-resume from persistence. */
  rebindSource(generation: number, delivery: Readonly<WindowDelivery>): Binding | Promise<Binding>;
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

export class AgentTransitionCoordinator {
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

  /** Until registerSource succeeds the original window remains installed.
   * Later failures rebind the same living source in a fresh generation. */
  async transitionObserve<SwitchTarget, SwitchBinding>(
    deps: SwitchObserveDependencies<SwitchTarget, SwitchBinding>,
  ): Promise<AgentTransitionOutcome> {
    if (this.running) throw new TransitionInProgressError();
    this.running = true;
    const generation = ++this.generationValue;
    let target: SwitchTarget | undefined;
    let targetCleaned = false;
    let sourceRegistered = false;
    const delivery: WindowDelivery = { stage: 'unbound' };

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
      target = await phase('rebind-target', () => deps.rebindTarget(generation, delivery));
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
        const binding = await deps.rebindSource(recoveryGeneration, delivery);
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
