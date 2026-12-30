export type LeaveReason = 'switch' | 'archive' | 'restore' | 'delete' | 'replace' | 'preset' | 'close-side' | 'quit';
export type LeaveLoss = {
    id: string;
    kind: 'turn' | 'queue' | 'claimed' | 'draft' | 'form' | 'shell' | 'shell_result' | 'terminal' | 'request' | 'pending' | 'unknown' | 'job' | 'unreadable';
    version?: string;
};
export type LeaveDecision = {
    kind: 'keep';
} | {
    kind: 'block';
    hint: string;
} | {
    kind: 'confirm';
    items: string;
    key: string;
};
/** Switches keep the live handle and its editors. Archive and replacement
 * must not discard work. Only an explicit discard can end a pane or process. */
export declare function decideLeave(reason: LeaveReason, { transitionInProgress, losses, }: {
    transitionInProgress?: boolean;
    losses?: readonly LeaveLoss[];
}): LeaveDecision;
/** The last turn boundary wins. Only an open turn since this handle
 * loaded is at risk. A broken sequence number cannot prove a cold tail. */
export declare function openDurableTurnStartSeq(events: ArrayLike<{
    type?: unknown;
    seq?: unknown;
}>, loadWatermark?: number): number | null;
