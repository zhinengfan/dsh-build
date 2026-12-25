/**
 * Warm switch-back prefix proof.
 *
 * The old proof compared only the single boundary event `(seq, kind, time)`.
 * A legal append that rewrites an EARLIER row (e.g. `image/offload` turning
 * `[Image 1]` into `[Image 1 · offloaded · pic.png]`) kept that boundary and
 * produced a false warm hit, so the target rendered a stale prefix.
 *
 * The proof is now a SHA-256 digest over EVERY delivered prefix frame: a
 * complete deterministic encoding of all fold/display-affecting fields (seq,
 * kind, payload — including content/text, tool arguments/results/meta and
 * attachments — display, surfaceOp, time, sourceEventSeqs and the durability
 * flags) plus the projection version. The first hash kept only the low 8 bits
 * of each UTF-16 unit, so 「一」(U+4E00) and 「伀」(U+4F00) collided, and an
 * earlier frame's `time`/`display` never entered the canonical form at all.
 * The Rust cache stores the digest computed at bind time and the probe returns
 * it; a replay whose prefix digest differs is a clean miss and goes through a
 * full replay.
 *
 * The digest is computed only in TypeScript (the Rust side treats it as an
 * opaque string), so there is exactly one implementation to keep stable.
 * Bump {@link HISTORY_PROJECTION_VERSION} whenever the projector changes how a
 * prefix frame is shaped — or how the digest itself is computed, so no digest
 * written by an older build can ever match.
 */
import { createHash } from 'node:crypto';
/** Bump when the projector's prefix-frame shape OR the digest encoding changes. */
export const HISTORY_PROJECTION_VERSION = 5;
/**
 * The complete canonical form of one prefix frame: every field that can change
 * what the fold renders. `JSON.stringify` gives a deterministic encoding of the
 * whole payload tree (content/text, tool arguments, results, meta,
 * attachments) in full Unicode; the envelope fields around it are joined with
 * separators that cannot occur in the encoded values.
 */
function canonical(event) {
    return JSON.stringify([
        event.seq,
        event.kind,
        event.payload ?? null,
        event.display ?? null,
        event.surfaceOp ?? null,
        event.time ?? null,
        event.sourceEventSeqs ?? null,
        event.control === true,
        event.transient === true,
    ]);
}
/**
 * Digest of every durable prefix frame (`seq <= upToSeq`, excluding the
 * resync/control sentinel) plus the projection version. Stable for a given
 * replay and invalidated by any payload/kind/seq/time/display change in the
 * prefix.
 */
export function prefixDigest(events, upToSeq, projectionVersion = HISTORY_PROJECTION_VERSION) {
    const hash = createHash('sha256');
    hash.update(`v${projectionVersion}\u0000`);
    for (const event of events) {
        if (event.seq > upToSeq && event.seq !== Number.MAX_SAFE_INTEGER)
            continue;
        if (event.control === true || event.transient === true)
            continue;
        hash.update(canonical(event));
        hash.update('\u0001');
    }
    return hash.digest('hex');
}
/**
 * True when a frame AFTER the prefix can retroactively change an EARLIER
 * row's projection. Delta delivery only restores the prefix and folds the
 * suffix, so such an event would leave the restored prefix stale. In that case
 * the host must fall back to a full replay even when the prefix digest matches.
 */
export function prefixAffectedBySuffix(events, appliedSeq) {
    for (const event of events) {
        if (event.seq <= appliedSeq)
            continue;
        if (event.kind === 'image_offload' || event.kind === 'user_message_update')
            return true;
        const op = event.surfaceOp;
        if (op !== undefined && op !== 'append' && op.startSeq <= appliedSeq)
            return true;
        const sourceSeqs = event.sourceEventSeqs;
        if (sourceSeqs !== undefined && sourceSeqs.some((seq) => seq <= appliedSeq))
            return true;
        const payload = event.payload;
        if (payload !== null && typeof payload === 'object') {
            for (const key of ['targetSeq', 'userMessageSeq', 'rewritesSeq']) {
                const value = payload[key];
                if (typeof value === 'number' && value <= appliedSeq)
                    return true;
            }
        }
    }
    return false;
}
//# sourceMappingURL=history-prefix.js.map