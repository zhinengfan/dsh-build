/**
 * terminal-ship guard for the process console.
 *
 * While the Rust TUI owns the terminal (raw mode + inline viewport) the hardware
 * cursor sits inside the composer row, so a `process.stdout/stderr.write` lands
 * on the input line. Ratatui only emits cells that changed against the previous
 * frame, and those cells were already blank there, so the text survives the next
 * repaint until something overwrites it — the reported symptom: a host log line
 * sitting in the composer, overlapping the placeholder, and staying after a
 * model switch back.
 *
 * Host code still writes to the console: `@deepseek-ai/dsh-llm-deepseek-api-key`
 * reports its `GET /models` listing with `console.error(LOG_TAG, …)` because
 * product profiles mount no console exporter for `ctx.logger` (upstream comment:
 * "product profiles mount no console exporter"). already forbids
 * diagnostics on stdout/stderr during ownership; this guard enforces it for
 * every JS-side console write.
 *
 * Hold lines in memory until the TUI releases the terminal, then flush
 * them once to stderr.
 * The backlog is bounded so a chatty host cannot grow memory or flood the exit
 * output; the flush header reports how many older lines were omitted. A line
 * that never ends is bounded too: its first 4 KiB stay with the same visible
 * ellipsis `emit` uses, and the rest is discarded until the newline.
 *
 * Rust writes its frames through its own file descriptors and never through
 * these streams, so the guard cannot disturb the TUI's own output.
 */
export interface ConsoleCaptureOptions {
    /** Plugin label used for both each buffered line and the flush header. */
    label: string;
    /** Release-flush sink; defaults to `process.stderr.write` after the streams are restored. */
    flush?: (text: string) => void;
    /** Backlog caps (defaults: 200 lines / 32 KiB / 4 KiB per line). */
    maxLines?: number;
    maxChars?: number;
}
export interface ConsoleCapture {
    /** Restore both streams, then flush the backlog. Idempotent. */
    release(): void;
    /** Lines currently held for the release flush (diagnostics/tests). */
    buffered(): number;
    /** Characters held in the two trailing partial lines (bounded; diagnostics/tests). */
    pendingChars(): number;
}
/** Redirect `process.stdout/stderr.write` into a bounded buffer until {@link ConsoleCapture.release}. */
export declare function captureConsoleWrites(options: ConsoleCaptureOptions): ConsoleCapture;
