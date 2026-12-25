export interface ClaimAttemptFailure {
    sessionId: string;
    error: unknown;
}
/** 认领结果：`claimed` 携带成功值，`exhausted` 携带全部失败。 */
export type ClaimOutcome<T> = {
    status: 'claimed';
    sessionId: string;
    value: T;
} | {
    status: 'exhausted';
    failures: readonly ClaimAttemptFailure[];
};
/** Finish each attempt before requesting another write lease. Racing an
 * unsettled restore against a timeout can publish two agents. */
export declare function claimDraft<T, Candidate extends {
    sessionId: string;
}>(candidates: readonly Candidate[], attempt: (candidate: Candidate) => Promise<T | undefined>, signal?: AbortSignal): Promise<ClaimOutcome<T>>;
