import type { SessionEvent, UserMessage } from '@deepseek-ai/dsh-session';
export type Delivery = 'queued' | 'claimed' | 'withdrawn' | 'user' | 'ended';
/** Fold the two RC2 Inbox lists by position. Even an unrelated or inherited
 * insertion occupies a slot. No removal outcome means a claim, and returning
 * that claim to the queue is a new insertion of the very same ID. */
export declare function foldDelivery(events: readonly SessionEvent[], select: (item: UserMessage, event: SessionEvent, index: number) => boolean): {
    results: Map<string, Delivery>;
    unsettled: string[];
};
