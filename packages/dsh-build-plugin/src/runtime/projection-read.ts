import type { Context } from '@deepseek-ai/cordis';
import type { ReadonlySessionData } from '@deepseek-ai/dsh-session-data';
import type { ProjectionStateMeta } from '@deepseek-ai/dsh-session-projection';

export interface ProjectionRead<Values> {
  readonly asOfSeq: number;
  readonly values: Values;
  readonly meta: Record<string, Pick<ProjectionStateMeta, 'registered' | 'error'> & { seq: number }>;
}

/** A failed unit still returns its last good value. Only trust the requested
 * key at this cut, regardless of errors in other units. */
export function currentProjection<Values, Key extends keyof Values & string>(
  cut: ProjectionRead<Values> | undefined, key: Key,
): Values[Key] | undefined {
  const meta = cut?.meta[key];
  if (cut && meta?.registered === true && meta.error === false && meta.seq === cut.asOfSeq) return cut.values[key];
}

/** Missing, failed and stale projections cannot prove that input is safe. */
export function inboxIsEmpty(ctx: Context, data: ReadonlySessionData): boolean | undefined {
  const cut = ctx.get('sessionProjections')?.getProjections(data, ['inbox']);
  const inbox = currentProjection(cut, 'inbox');
  if (!cut || cut.error !== undefined || cut.asOfSeq !== data.seq - 1 || !inbox
    || !Array.isArray(inbox['next-turn']) || !Array.isArray(inbox['next-step'])) return;
  return inbox['next-turn'].length === 0 && inbox['next-step'].length === 0;
}
