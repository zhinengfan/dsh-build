/** A failed unit still returns its last good value. Only trust the requested
 * key at this cut, regardless of errors in other units. */
export function currentProjection(cut, key) {
    const meta = cut?.meta[key];
    if (cut && meta?.registered && meta.error === false && meta.seq === cut.asOfSeq)
        return cut.values[key];
}
//# sourceMappingURL=projection-read.js.map