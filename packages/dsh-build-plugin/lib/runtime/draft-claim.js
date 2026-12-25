/** Finish each attempt before requesting another write lease. Racing an
 * unsettled restore against a timeout can publish two agents. */
export async function claimDraft(candidates, attempt, signal) {
    const failures = [];
    for (const candidate of candidates) {
        signal?.throwIfAborted();
        const sessionId = candidate.sessionId;
        if (typeof sessionId !== 'string' || sessionId.length === 0)
            continue;
        try {
            const value = await attempt(candidate);
            if (value !== undefined)
                return { status: 'claimed', sessionId, value };
        }
        catch (error) {
            signal?.throwIfAborted();
            failures.push({ sessionId, error });
        }
    }
    return { status: 'exhausted', failures };
}
//# sourceMappingURL=draft-claim.js.map