import type { Context } from '@deepseek-ai/cordis';
import type { ReadonlySessionData } from '@deepseek-ai/dsh-session-data';
import type { ProjectionStateMeta } from '@deepseek-ai/dsh-session-projection';
export interface ProjectionRead<Values> {
    readonly asOfSeq: number;
    readonly values: Values;
    readonly meta: Record<string, Pick<ProjectionStateMeta, 'registered' | 'error'> & {
        seq: number;
    }>;
}
/** A failed unit still returns its last good value. Only trust the requested
 * key at this cut, regardless of errors in other units. */
export declare function currentProjection<Values, Key extends keyof Values & string>(cut: ProjectionRead<Values> | undefined, key: Key): Values[Key] | undefined;
/** Missing, failed and stale projections cannot prove that input is safe. */
export declare function inboxIsEmpty(ctx: Context, data: ReadonlySessionData): boolean | undefined;
