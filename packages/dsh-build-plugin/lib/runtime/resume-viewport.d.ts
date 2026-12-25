/**
 * dsh-build — disposable Fullscreen viewport checkpoints (Unit 5B).
 *
 * An un-prewarmed cold open pays the host's log read before anything can be
 * painted: 159 ms to decode and validate the 9.4 MB / 15,700-event v4 log on
 * the local corpus. A checkpoint removes that wait from the visible path by
 * storing the TAIL of the already-projected replay, so the TUI can paint the
 * settled rows immediately while the real `agents.resume()` and full hydration
 * run behind them.
 *
 * What is stored is projection output, not raw JSONL: settled presentation
 * frames (tool cards already paired, compaction markers already placed) that
 * replay through the ordinary presentation path.
 *
 * A checkpoint is valid ONLY for the exact physical identity it was written
 * against — `(sessionId, path, host revision)` — plus the projection contract
 * version and the tool-presenter fingerprint that produced the cards.
 * Anything else is a miss, and a miss costs exactly the old cold path. Every
 * entry is disposable: missing, corrupt, truncated or stale files are
 * ignored, and the store is bounded by entry count and total bytes.
 *
 * a checkpoint may only carry the durable display vocabulary the fold
 * renders as content ({@link PREVIEW_KINDS}), in strictly increasing seq
 * order, with the business fields each kind needs to paint. Window-control
 * and lifecycle kinds never ride a checkpoint — even with `control` unset or
 * false — so a corrupted preview cannot rewrite the mounted window's
 * identity. Any violation is a whole-checkpoint miss.
 */
import type { PresentationEvent } from '../types.js';
/**
 * Serialized size budget for one checkpoint (the plan's 5-15 KB). The viewport
 * paints the end of the conversation first, so a bounded tail is what keeps the
 * read at a few milliseconds instead of a second cold decode.
 */
export declare const CHECKPOINT_BYTE_CAP: number;
/** Injectable filesystem seam (the real store uses `node:fs/promises`). */
export interface CheckpointFs {
    mkdir(path: string, options: {
        recursive: boolean;
        mode: number;
    }): Promise<void>;
    readFile(path: string, encoding: 'utf8'): Promise<string>;
    writeFileAtomic(path: string, data: string, options: {
        mode: number;
        dirMode: number;
    }): Promise<void>;
    readdir(path: string): Promise<string[]>;
    stat(path: string): Promise<{
        size: number;
        mtimeMs: number;
    }>;
    rm(path: string, options: {
        force: boolean;
    }): Promise<void>;
}
/**
 * A fingerprint of the presenter inputs that shape tool cards: the registered
 * tool names. The views come from per-tool definitions, so a different tool set
 * can render a different card for the same log. Names only, sorted.
 */
export declare function presenterFingerprint(names: readonly string[]): string;
/**
 * A disposable, byte- and count-bounded store of Fullscreen viewport
 * checkpoints, keyed by the physical identity they were written for.
 */
export declare class ViewportCheckpointStore {
    private readonly dir;
    private readonly fs;
    private constructor();
    /** Open the store under the DSH cache root, creating it. */
    static open(dir?: string, fs?: CheckpointFs): Promise<ViewportCheckpointStore>;
    private pathFor;
    /**
     * The verified frames for one session under one identity.
     *
     * @returns the frames when the file parses, matches the identity and the
     *   presenter fingerprint; `undefined` for every other case.
     */
    read(sessionId: string, key: string, presenter: string): Promise<{
        frames: PresentationEvent[];
        fromSeq: number;
        throughSeq: number;
    } | undefined>;
    /**
     * Write (or replace) one session's checkpoint from a full replay fold.
     *
     * Only the tail is kept, walking back from the newest frame until the
     * serialized size reaches {@link CHECKPOINT_BYTE_CAP}.
     */
    write(sessionId: string, key: string, presenter: string, frames: readonly PresentationEvent[]): Promise<void>;
    /** Remove one session's checkpoint (identity changed, or a clean rollback). */
    drop(sessionId: string): Promise<void>;
    /**
     * Evict the oldest entries until BOTH the entry count and the total byte
     * budget hold. Ordering is by mtime: the least recently touched
     * entries are the least likely to be opened next. A 25-file store therefore
     * drops exactly the one oldest file, and an oversized newest entry is
     * evicted rather than retained.
     */
    enforceBounds(): Promise<void>;
}
