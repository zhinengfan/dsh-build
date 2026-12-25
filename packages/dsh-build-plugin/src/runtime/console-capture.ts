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

type Stream = { write: (...args: unknown[]) => unknown };
type Channel = 'stdout' | 'stderr';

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

const DEFAULT_MAX_LINES = 200;
const DEFAULT_MAX_CHARS = 32 * 1024;
const MAX_LINE_CHARS = 4 * 1024;

const STREAMS: ReadonlyArray<readonly [Channel, () => Stream | undefined]> = [
  ['stdout', () => process.stdout as unknown as Stream | undefined],
  ['stderr', () => process.stderr as unknown as Stream | undefined],
];

function decodeChunk(chunk: unknown, encoding: unknown): string {
  if (typeof chunk === 'string') return chunk;
  if (chunk instanceof Uint8Array) {
    const charset = typeof encoding === 'string' ? (encoding as BufferEncoding) : 'utf8';
    return Buffer.from(chunk).toString(charset);
  }
  return String(chunk);
}

/** Redirect `process.stdout/stderr.write` into a bounded buffer until {@link ConsoleCapture.release}. */
export function captureConsoleWrites(
  options: ConsoleCaptureOptions,
): ConsoleCapture {
  const maxLines = options.maxLines ?? DEFAULT_MAX_LINES;
  const maxChars = options.maxChars ?? DEFAULT_MAX_CHARS;
  const tails: Record<Channel, string> = { stdout: '', stderr: '' };
  /** True while discarding the rest of an oversized line until its newline. */
  const tailOverflow: Record<Channel, boolean> = { stdout: false, stderr: false };
  const backlog: string[] = [];
  let backlogChars = 0;
  let omitted = 0;
  let released = false;
  const restores: Array<() => void> = [];

  const buffer = (line: string): void => {
    backlog.push(line);
    backlogChars += line.length;
    while (backlog.length > 0 && (backlog.length > maxLines || backlogChars > maxChars)) {
      const dropped = backlog.shift();
      backlogChars -= dropped?.length ?? 0;
      omitted += 1;
    }
  };

  const emit = (channel: Channel, raw: string): void => {
    const text = raw.length > MAX_LINE_CHARS ? `${raw.slice(0, MAX_LINE_CHARS)}…` : raw;
    const line = `[${options.label}] console.${channel}: ${text}`;
    buffer(line);
  };

  const feed = (channel: Channel, text: string): void => {
    // An oversized line's prefix is already capped; its remainder is discarded
    // until the newline that ends it (the capped line is emitted then), so no
    // unbounded tail may grow when a writer keeps emitting without newlines.
    if (tailOverflow[channel]) {
      const end = text.search(/\r?\n/);
      if (end === -1) return;
      text = text.slice(end).replace(/^\r?\n/, '');
      tailOverflow[channel] = false;
      const truncated = tails[channel];
      tails[channel] = '';
      if (truncated.length > 0) emit(channel, truncated);
    }
    const parts = (tails[channel] + text).split(/\r?\n/);
    let tail = parts.pop() ?? '';
    if (tail.length > MAX_LINE_CHARS) {
      // Keep the bounded prefix with the same visible ellipsis `emit` uses; the
      // continuation is dropped until this logical line ends.
      tail = `${tail.slice(0, MAX_LINE_CHARS)}…`;
      tailOverflow[channel] = true;
    }
    tails[channel] = tail;
    for (const part of parts) {
      if (part.length > 0) emit(channel, part);
    }
  };

  for (const [channel, streamOf] of STREAMS) {
    const stream = streamOf();
    if (stream === undefined || typeof stream.write !== 'function') continue;
    const original = stream.write;
    // Signature mirror of Node's writable stream: write(chunk[, encoding][, callback]).
    const patched = (chunk: unknown, encoding?: unknown, callback?: unknown): boolean => {
      try {
        feed(channel, decodeChunk(chunk, encoding));
      } catch {
        // Diagnostics must never fail the host; the terminal stays untouched.
      }
      const done = typeof encoding === 'function' ? encoding : callback;
      if (typeof done === 'function') (done as () => void)();
      return true;
    };
    stream.write = patched;
    restores.push(() => {
      stream.write = original;
    });
  }

  return {
    buffered: () => backlog.length,
    pendingChars: () => tails.stdout.length + tails.stderr.length,
    release(): void {
      if (released) return;
      released = true;
      for (const restore of restores.splice(0).reverse()) restore();
      // A trailing partial line is still a real diagnostic: settle it.
      for (const channel of ['stdout', 'stderr'] as const) {
        const tail = tails[channel];
        tails[channel] = '';
        tailOverflow[channel] = false;
        if (tail.length > 0) emit(channel, tail);
      }
      if (backlog.length === 0) return;
      const omittedNote = omitted > 0 ? `, ${omitted} older line(s) omitted` : '';
      const header =
        `[${options.label}] host console output captured while the TUI owned the terminal `
        + `(${backlog.length} line(s)${omittedNote}):`;
      const text = `${header}\n${backlog.map((line) => `  ${line}`).join('\n')}\n`;
      backlog.length = 0;
      backlogChars = 0;
      try {
        (options.flush ?? ((chunk) => process.stderr.write(chunk)))(text);
      } catch {
        // A closed stderr must not break teardown.
      }
    },
  };
}
