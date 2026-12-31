import type { Context } from '@deepseek-ai/cordis';
import type { SessionId } from '@deepseek-ai/dsh-session';
import type { SessionSearchQuery } from '@deepseek-ai/dsh-session-search';
type Segment = {
    text: string;
    highlight?: true;
};
type SearchHit = {
    sessionId: string;
    field: string;
    seq?: number;
    time?: number;
    snippet?: string;
    segments?: Segment[];
};
type ScopedQuery = SessionSearchQuery & {
    includeSessionIds: readonly SessionId[];
};
export type SearchSnapshot = {
    items: SearchHit[];
    building?: boolean;
    complete?: boolean;
    hasMore?: boolean;
    stalled?: boolean;
    scopeIncomplete?: boolean;
    retryAfterMs?: number;
    counts?: {
        indexed: number;
        total: number;
    };
    error?: string;
};
/** One picker query. Only a visible picker can ask for another page or a timed index recheck. */
export declare class ResumeSearch {
    private readonly ctx;
    private readonly scopeIncomplete;
    private readonly signal;
    private readonly publish;
    private readonly hits;
    private readonly allowed;
    private request;
    private next?;
    private retries;
    private paged;
    constructor(ctx: Context, request: ScopedQuery, scopeIncomplete: boolean, signal: AbortSignal, publish: (result: SearchSnapshot) => void);
    matches(query: string, ids: readonly SessionId[], followUp: 'more' | 'retry'): boolean;
    private send;
    read(followUp?: 'more' | 'retry'): Promise<void>;
}
export {};
