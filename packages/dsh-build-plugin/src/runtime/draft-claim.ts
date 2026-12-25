export interface ClaimAttemptFailure {
  sessionId: string;
  error: unknown;
}

/** 认领结果：`claimed` 携带成功值，`exhausted` 携带全部失败。 */
export type ClaimOutcome<T> =
  | { status: 'claimed'; sessionId: string; value: T }
  | { status: 'exhausted'; failures: readonly ClaimAttemptFailure[] };

/** Finish each attempt before requesting another write lease. Racing an
 * unsettled restore against a timeout can publish two agents. */
export async function claimDraft<T, Candidate extends { sessionId: string }>(
  candidates: readonly Candidate[],
  attempt: (candidate: Candidate) => Promise<T | undefined>,
  signal?: AbortSignal,
): Promise<ClaimOutcome<T>> {
  const failures: ClaimAttemptFailure[] = [];
  for (const candidate of candidates) {
    signal?.throwIfAborted();
    const sessionId = candidate.sessionId;
    if (typeof sessionId !== 'string' || sessionId.length === 0) continue;
    try {
      const value = await attempt(candidate);
      if (value !== undefined) return { status: 'claimed', sessionId, value };
    } catch (error) {
      signal?.throwIfAborted();
      failures.push({ sessionId, error });
    }
  }
  return { status: 'exhausted', failures };
}
