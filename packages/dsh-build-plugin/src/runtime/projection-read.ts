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
  if (cut && meta?.registered && meta.error === false && meta.seq === cut.asOfSeq) return cut.values[key];
}
