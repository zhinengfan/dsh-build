import type { ShellLifecycleEvent } from './types.js';
/**
 * Validate one raw lifecycle record against the versioned schema.
 * Returns the validated record on success, or `null` when the record is
 * malformed (caller falls back to generic presentation).
 *
 * Malformed means: wrong version, missing/wrong-type required fields,
 * unknown state, non-safe-integer seq, or malformed optional fields
 * (sandbox shape, stdoutTruncated, etc.).
 */
export declare function validateShellEvent(raw: unknown): ShellLifecycleEvent | null;
/** Identity carried by one already-settled Manual Shell message. */
export interface ShellCarrierIdentity {
    /** Stable official message id (`user/message` data.id). */
    readonly messageId: string;
    /** Durable execution identity used by the Shell presenter. */
    readonly executionId: string;
}
/**
 * Read the identity of one settled shell carrier from a message-shaped value.
 *
 * The same message object is persisted first inside an official
 * `agent/inbox/spliced` insert and later as the official `user/message`; both
 * carry `source.kind='dsh-build'` and `meta['dsh-build/shell']`. This helper
 * validates the full historical record and returns the identities used to
 * deduplicate the same execution during replay and search.
 */
export declare function shellCarrierIdentity(message: unknown): ShellCarrierIdentity | null;
/** Whether one value is a fully valid, already-settled Manual Shell message. */
export declare function isSettledShellCarrierMessage(message: unknown): boolean;
