/**
 * dsh-build — live-event batcher (the JS half of the backpressure
 * contract: durable events are never dropped, deltas are coalesced at the
 * CALL level into one pushEvents per window, control is never queued behind
 * render deltas — control actions travel the TuiAction channel, not this queue).
 *
 * Thin by design: seq bookkeeping lives in index.ts, coalescing here is
 * window-batching only (no content merging — that would create a second
 * authoritative message state).
 *
 * 批窗口内事件**已在上游发射面带会话址**（projection 出口 /
 * control 出口盖章）；sink 语义不变 —— **不按址拆批**：一个 batcher 实例
 * 属于一次 enterChat 绑定（一个会话），同批必然单会话。跨会话的分拣在
 * Rust Ingress 按址做（bridge.rs），本层不重复。
 */
import type { Logger } from '@deepseek-ai/cordis';
import type { PresentationEvent } from './types.js';

export class EventBatcher {
  private pending: PresentationEvent[] = [];
  /** 与 `pending` 同窗口的合格活动 seq 标签（delivered 时取 max 作水位）。 */
  private pendingActivity: number[] = [];
  private timer: ReturnType<typeof setTimeout> | null = null;
  private closed = false;
  private closing = false;

  constructor(
    private readonly sink: (batch: PresentationEvent[], activitySeqs: readonly number[]) => void,
    private readonly delayMs: number,
    private readonly logger: Logger,
  ) {}

  /**
   * Queue one presentation event; the batch window starts on the first event.
   * `activitySeq` tags the durable source event this projection came from when
   * it satisfies the unread eligibility whitelist — the sink turns
   * the delivered window's tags into the watermark's `maxActivitySeq`.
   */
  push(event: PresentationEvent, activitySeq?: number): void {
    if (this.closed || this.closing) return;
    this.pending.push(event);
    if (activitySeq !== undefined) this.pendingActivity.push(activitySeq);
    if (this.timer === null) {
      this.timer = setTimeout(() => this.flush(), this.delayMs);
    }
  }

  /**
   * Drop the current coalescing window without delivering it. Used at a bind
   * boundary: the complete authoritative replay that follows already covers
   * every durable event in the window, so delivering the stale half-window
   * afterwards would duplicate (or interleave with) the replay. The batcher
   * stays open for the new binding.
   */
  discardPending(): void {
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
    this.pending = [];
    this.pendingActivity = [];
  }

  /** Deliver the current window in ONE pushEvents call (coalesced transport). */
  flush(): void {
    if (this.closed) return;
    if (this.timer !== null) {
      clearTimeout(this.timer);
      this.timer = null;
    }
    if (this.pending.length === 0) return;
    // Detach the attempt before calling into the native binding. If the
    // binding throws, the detached durable batch is put back in front of any
    // events queued re-entrantly during the callback (activity tags ride the
    // same detach/re-queue so a retried window keeps its watermark coverage).
    const batch = this.pending;
    const batchActivity = this.pendingActivity;
    this.pending = [];
    this.pendingActivity = [];
    try {
      this.sink(batch, batchActivity);
      if (this.closing && this.pending.length === 0) this.closed = true;
    } catch (error) {
      this.pending = batch.concat(this.pending);
      this.pendingActivity = batchActivity.concat(this.pendingActivity);
      this.logger.error(`[dsh-build-tui] pushEvents batch failed: ${error instanceof Error ? error.stack ?? error.message : String(error)}`);
      // Teardown must not leave a retry timer calling a disposed native
      // binding. The batch remains owned by this instance (and is therefore
      // not silently dropped), but closing the transport ends delivery.
      if (!this.closing && !this.closed && this.timer === null) {
        this.timer = setTimeout(() => this.flush(), this.delayMs);
      }
    }
  }

  /** Stop a dead UI transport without flushing or scheduling retries.
   * Pending projections remain here; their authoritative source is the log.
   */
  stop(): void {
    this.closed = true;
    this.closing = true;
    if (this.timer !== null) clearTimeout(this.timer);
    this.timer = null;
  }

  /** Flush any remaining durable events and stop accepting input. */
  close(): void {
    if (this.closed) return;
    this.closing = true;
    this.flush();
    if (this.pending.length === 0) this.closed = true;
  }
}
