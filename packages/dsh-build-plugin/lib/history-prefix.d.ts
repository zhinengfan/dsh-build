import type { PresentationEvent } from './types.js';
/** Bump when the projector's prefix-frame shape OR the digest encoding changes. */
export declare const HISTORY_PROJECTION_VERSION = 5;
/**
 * Digest of every durable prefix frame (`seq <= upToSeq`, excluding the
 * resync/control sentinel) plus the projection version. Stable for a given
 * replay and invalidated by any payload/kind/seq/time/display change in the
 * prefix.
 */
export declare function prefixDigest(events: readonly PresentationEvent[], upToSeq: number, projectionVersion?: number): string;
/**
 * True when a frame AFTER the prefix can retroactively change an EARLIER
 * row's projection. Delta delivery only restores the prefix and folds the
 * suffix, so such an event would leave the restored prefix stale. In that case
 * the host must fall back to a full replay even when the prefix digest matches.
 */
export declare function prefixAffectedBySuffix(events: readonly PresentationEvent[], appliedSeq: number): boolean;
