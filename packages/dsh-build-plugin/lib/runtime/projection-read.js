/** A failed unit still returns its last good value. Only trust the requested
 * key at this cut, regardless of errors in other units. */
export function currentProjection(cut, key) {
    const meta = cut?.meta[key];
    if (cut && meta?.registered === true && meta.error === false && meta.seq === cut.asOfSeq)
        return cut.values[key];
}
/** Missing, failed and stale projections cannot prove that input is safe. */
export function inboxIsEmpty(ctx, data) {
    const cut = ctx.get('sessionProjections')?.getProjections(data, ['inbox']);
    const inbox = currentProjection(cut, 'inbox');
    if (!cut || cut.error !== undefined || cut.asOfSeq !== data.seq - 1 || !inbox
        || !Array.isArray(inbox['next-turn']) || !Array.isArray(inbox['next-step']))
        return;
    return inbox['next-turn'].length === 0 && inbox['next-step'].length === 0;
}
//# sourceMappingURL=projection-read.js.map